//! Parsing what people type into a cell (and numeric text in formulas).
//!
//! Recognises numbers with thousands separators, percentages, currency, scientific notation,
//! fractions (`1 1/2`), dates (`3/4/2026`, `2026-03-04`, `4-Mar-2026`, `Mar 4, 2026`), times
//! (`10:30`, `10:30:15 PM`) and date-times. [`parse_input`] reads them the en-US way;
//! [`parse_input_in`] reads what someone types in another [`Region`]: its decimal and group
//! separators (`1.234,56`), currency symbol, day-month-year order (`25/09/2026`), month names
//! and AM/PM words.

use crate::date::{DateSystem, serial_from_ymd, time_fraction};
use crate::region::{DateOrder, EN_US, Grouping, Region};
use crate::value::{CellError, Value};

/// A parsed entry: its value and the number format Excel would apply automatically.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub value: Value,
    pub format: Option<&'static str>,
}

impl Parsed {
    /// Whether the entry was a bare number: nothing in it (currency, a percent sign, a date) says
    /// how to read or show it. A format that only keeps its decimal places
    /// ([`DataConversion::remove_trailing_zeros`]) doesn't count.
    pub fn is_bare_number(&self) -> bool {
        let keeps_decimals = |f: &str| DECIMALS.contains(&f) || DECIMALS_NO_INT.contains(&f);
        matches!(self.value, Value::Number(_)) && self.format.is_none_or(keeps_decimals)
    }
}

/// Excel's File › Options › Data › Automatic Data Conversion, for entering, pasting and loading
/// text (CSV): which number-like text becomes a number. The default converts everything, like
/// Excel and like GridCraft before the options existed; each switch only keeps more input as text.
/// Excel's fourth option, continuous letters and numbers to a date, stops conversions GridCraft
/// never makes (`12JAN2026` is always text); in its place [`Self::convert_dates`] covers every date
/// and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DataConversion {
    /// "Remove leading zeros and convert to a number": off keeps `0123` as text.
    pub remove_leading_zeros: bool,
    /// "Keep first 15 digits of long numbers and display in scientific notation": on converts
    /// every digit string, losing digits past the 15th and showing long ones as `1.24412E+11`.
    /// Off, nothing is cut short or turned into scientific notation: a number converts only when
    /// it has at most [`Self::long_number_digits`] digits and, with the default limit, General
    /// format shows it without scientific notation. Everything else stays text, as written.
    pub keep_first_15_digits: bool,
    /// The digit limit while `keep_first_15_digits` is off: 1–15, default [`GENERAL_DIGITS`] (11),
    /// remembered while the box is on. Above 11 the person allows scientific display for numbers
    /// up to that many digits (15 is where Excel's unchecked box stops); no digit is ever lost.
    pub long_number_digits: u8,
    /// "Convert digits surrounding the letter E to a number in scientific notation": off keeps
    /// `1244121406E6`, and any number written with an exponent, as text.
    pub digits_around_e: bool,
    /// "Remove trailing zeros after the decimal separator", GridCraft's addition to the list: on (the
    /// default, as in Excel) `720.0` shows and saves as `720`. Off, a number written with trailing
    /// decimal zeros gets a number format that shows them (`720.0` → `0.0`, `3.10` → `0.00`), so the
    /// grid shows it as written and a saved CSV writes it back the same. It stays a number.
    pub remove_trailing_zeros: bool,
    /// "Convert text that looks like a date or time to a date", GridCraft's addition in the place of
    /// Excel's fourth option: on (the default, as in Excel) `3/4/2026`, `2.6.70`, `4-Mar-2026` and
    /// `10:30` become dates and times. Off, they stay text, as written; numbers and fractions
    /// (`1 1/2`) still convert.
    pub convert_dates: bool,
}

/// `0.0` … `0.000000000000000`: the formats that keep trailing zeros
/// ([`DataConversion::remove_trailing_zeros`] off), by count.
const DECIMALS: [&str; 15] = [
    "0.0",
    "0.00",
    "0.000",
    "0.0000",
    "0.00000",
    "0.000000",
    "0.0000000",
    "0.00000000",
    "0.000000000",
    "0.0000000000",
    "0.00000000000",
    "0.000000000000",
    "0.0000000000000",
    "0.00000000000000",
    "0.000000000000000",
];

/// The same for numbers written without a leading digit (`.50` shows as `.50`, not `0.50`).
const DECIMALS_NO_INT: [&str; 15] = [
    "#.0",
    "#.00",
    "#.000",
    "#.0000",
    "#.00000",
    "#.000000",
    "#.0000000",
    "#.00000000",
    "#.000000000",
    "#.0000000000",
    "#.00000000000",
    "#.000000000000",
    "#.0000000000000",
    "#.00000000000000",
    "#.000000000000000",
];

/// The most digits a number may have and still convert with the long-number box off: past 15,
/// digits would be lost.
pub const MAX_LONG_NUMBER_DIGITS: u8 = 15;

/// The characters General format has for a number (`GENERAL_WIDTH` in gridcraft-numfmt, which
/// checks the two agree): a number that needs more is shown in scientific notation.
pub const GENERAL_DIGITS: u8 = 11;

/// Whether General format shows every digit of `n`: no scientific notation and no rounding. That
/// holds when `n` isn't below 1E-4 (General switches to scientific there) and its shortest exact
/// decimal form fits in [`GENERAL_DIGITS`] characters (gridcraft-numfmt checks this against
/// `format_general_fit`).
pub fn general_shows_exactly(n: f64) -> bool {
    n == 0.0 || (n.is_finite() && n.abs() >= 1e-4 && format!("{n}").len() <= usize::from(GENERAL_DIGITS))
}

impl Default for DataConversion {
    fn default() -> Self {
        DataConversion {
            remove_leading_zeros: true,
            keep_first_15_digits: true,
            long_number_digits: GENERAL_DIGITS,
            digits_around_e: true,
            remove_trailing_zeros: true,
            convert_dates: true,
        }
    }
}

impl DataConversion {
    /// Every conversion on, like Excel's "Enable all default data conversions" checkbox. Off,
    /// everything number-like is kept as written.
    pub fn all(&self) -> bool {
        self.remove_leading_zeros && self.keep_first_15_digits && self.digits_around_e && self.remove_trailing_zeros && self.convert_dates
    }

    /// Whether `plain`, text [`parse_plain`] read in region `r`, may become the number `n` (with
    /// its sign: in accounting parentheses `plain` has none, and `(12345678901)` decides as
    /// `-12345678901` does). Digits are counted as written: leading zeros count, the sign,
    /// currency, separators, the decimal point and the exponent don't.
    fn converts(&self, plain: &str, n: f64, r: &Region) -> bool {
        let (mantissa, exponent) = match plain.split_once(['e', 'E']) {
            Some((m, _)) => (m, true),
            None => (plain, false),
        };
        if exponent && !self.digits_around_e {
            return false;
        }
        let int: String = mantissa.split(r.decimal).next().unwrap_or("").chars().filter(char::is_ascii_digit).collect();
        if !self.remove_leading_zeros && int.len() > 1 && int.starts_with('0') {
            return false;
        }
        if self.keep_first_15_digits {
            return true;
        }
        // A hand-edited prefs.json can hold any number: stay within the limits the command allows.
        let max = self.long_number_digits.clamp(1, MAX_LONG_NUMBER_DIGITS);
        // Up to 11 digits a number converts only when General shows it as written: nothing turns
        // into scientific notation (a negative 11-digit number, 0.00001) or gets rounded. A
        // higher limit is the person allowing that for numbers that long. A number written with
        // an exponent already is scientific: the E option decides about it.
        let shown_ok = exponent || max > GENERAL_DIGITS || general_shows_exactly(n);
        mantissa.chars().filter(char::is_ascii_digit).count() <= usize::from(max) && shown_ok
    }

    /// With [`Self::remove_trailing_zeros`] off, the format that shows the plain number `plain` with
    /// the decimal places it was written with, when General would drop trailing zeros. `None` when
    /// General already shows it as written, past 15 decimals, or with more than 15 significant
    /// digits: a number format rounds to 15, so a file saved with the shown text would lose the last
    /// digit of `1000000000000001.0`, where General saves a whole number in full.
    fn decimals_format(&self, plain: &str) -> Option<&'static str> {
        if self.remove_trailing_zeros {
            return None;
        }
        let body = plain.trim_start_matches(['-', '+']).trim_start();
        let (int, frac) = body.split_once('.')?;
        if !frac.ends_with('0') || !frac.bytes().all(|b| b.is_ascii_digit()) || !int.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let digits = [int, frac].concat();
        if digits.trim_matches('0').len() > usize::from(MAX_LONG_NUMBER_DIGITS) {
            return None;
        }
        let table = if int.is_empty() { &DECIMALS_NO_INT } else { &DECIMALS };
        table.get(frac.len().checked_sub(1)?).copied()
    }
}

/// Interprets typed cell input (not formulas) the en-US way. Text that isn't a number, date,
/// boolean or error stays text. A leading apostrophe forces text. Files and imports use this.
pub fn parse_input(s: &str, sys: DateSystem) -> Parsed {
    parse_input_with(s, sys, &DataConversion::default())
}

/// [`parse_input`] under the Automatic Data Conversion options (typed input, paste, CSV import).
pub fn parse_input_with(s: &str, sys: DateSystem, conv: &DataConversion) -> Parsed {
    parse_input_in_with(s, sys, &EN_US, conv)
}

/// [`parse_input`] for what a person types in `region`. The formats it returns are canonical
/// format codes (`m/d/yyyy` is the system short date, which the region's display decides).
pub fn parse_input_in(s: &str, sys: DateSystem, region: &Region) -> Parsed {
    parse_input_in_with(s, sys, region, &DataConversion::default())
}

/// Whether what a person typed in `region` reads as a number there, but `conv` keeps it as text. An
/// editor asks before it respells an entry for [`parse_input`]: text that stays text keeps the
/// spelling typed (`007,50` in de-DE, not `007.50`).
pub fn keeps_as_text(input: &str, sys: DateSystem, region: &Region, conv: &DataConversion) -> bool {
    matches!(parse_input_in_with(input, sys, region, conv).value, Value::Text(_))
        && matches!(parse_input_in(input, sys, region).value, Value::Number(_))
}

/// The parser behind them: text read the `region` way, then kept as text where `conv` says so.
fn parse_input_in_with(s: &str, sys: DateSystem, region: &Region, conv: &DataConversion) -> Parsed {
    if s.is_empty() {
        return Parsed { value: Value::Empty, format: None };
    }
    if let Some(rest) = s.strip_prefix('\'') {
        return Parsed { value: Value::text(rest), format: None };
    }
    let t = s.trim();
    if t.eq_ignore_ascii_case("TRUE") {
        return Parsed { value: Value::Bool(true), format: None };
    }
    if t.eq_ignore_ascii_case("FALSE") {
        return Parsed { value: Value::Bool(false), format: None };
    }
    if let Some(e) = CellError::parse(t) {
        return Parsed { value: Value::Error(e), format: None };
    }
    if let Some((n, f)) = parse_numeric(t, sys, region, conv) {
        return Parsed { value: Value::number(n), format: f };
    }
    Parsed { value: Value::text(s), format: None }
}

/// The canonical spelling of human-entered plain numeric text with regional marks. Validates
/// grouping before translating it; a different decimal convention never silently wins. Leaves
/// dates, fractions, and currencies other than `$` to their existing entry paths.
pub fn canonical_number_input(input: &str, region: &Region) -> Option<String> {
    let t = input.trim();
    let accounting = parenthesized(t);
    let plain = accounting.as_deref().unwrap_or(t);
    if !plain.chars().all(|c| {
        c.is_ascii_digit() || matches!(c, '+' | '-' | 'e' | 'E' | '%' | '$') || c.is_whitespace() || c == region.decimal || region.is_group(c)
    }) || accounting.as_ref().is_some_and(|s| s.strip_prefix('$').map_or(s.as_str(), str::trim_start).starts_with(['-', '+', '(']))
    {
        return None;
    }
    let (_, style) = parse_plain(plain, region)?;
    let mut canonical: String = t.chars().filter(|&c| !region.is_group(c)).map(|c| if c == region.decimal { '.' } else { c }).collect();
    if matches!(style, Some("#,##0" | "#,##0.00")) {
        // Rewrite Indian groups into the canonical three-digit pattern without converting to an
        // f64 and back, so recorded commands preserve the original number and inferred style.
        let start = canonical.find(|c: char| c.is_ascii_digit())?;
        let count = canonical[start..].bytes().take_while(u8::is_ascii_digit).count();
        let (prefix, rest) = canonical.split_at(start);
        let (digits, suffix) = rest.split_at(count);
        let mut grouped = String::with_capacity(canonical.len() + count / 3);
        grouped.push_str(prefix);
        for (i, d) in digits.bytes().enumerate() {
            if i > 0 && (count - i).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(char::from(d));
        }
        grouped.push_str(suffix);
        canonical = grouped;
    }
    Some(canonical)
}

/// What a person typed in `region`, spelled so that [`parse_input`] (the canonical en-US reader
/// that commands, macros and files use) reads the same value and, where it can, the same
/// automatic format: `25/09/2026` in en-GB becomes `9/25/2026`, `05.12.2026` in de-DE
/// `12/5/2026`, `1.234,5` in de-DE `1234.5`. `None` when the input needs no change: both
/// readers agree, or it is a formula or forced text. When the en-US reader would turn the region's
/// text into a number or a numeric date (`1.234` in a region that groups with spaces, `$1.234`
/// where the currency isn't `$`), the input comes back as forced text (`'…`): the value is never
/// guessed in the other convention.
pub fn canonical_typed_input(input: &str, sys: DateSystem, region: &Region) -> Option<String> {
    if input.starts_with(['\'', '=']) {
        return None;
    }
    if let Some(number) = canonical_number_input(input, region) {
        return Some(number);
    }
    let regional = parse_input_in(input, sys, region);
    let us = parse_input(input, sys);
    if regional == us {
        return None;
    }
    if let Value::Number(n) = regional.value {
        let candidates = spellings(n, sys);
        // The same value and automatic format. Otherwise the same value in the same kind of
        // format (a date stays a date, a time a time, a date with a time both), and anything else
        // (a currency the canonical reader doesn't know, `3 €`) the plain number, never a date or
        // time that happens to share its serial.
        let kind = format_kind(regional.format);
        let same = |c: &&String| parse_input(c, sys) == regional;
        let value = |c: &&String| {
            let p = parse_input(c, sys);
            matches!(p.value, Value::Number(m) if m == n) && format_kind(p.format) == kind
        };
        if let Some(c) = candidates.iter().find(same).or_else(|| candidates.iter().find(value)) {
            return Some(c.clone());
        }
        return Some(format!("'{input}"));
    }
    // The region reads text. Quote it only where the en-US reader would make a number out of the
    // same digits; unambiguous words (`Mar 4, 2026`, `TRUE`) keep their canonical meaning.
    let digits_only = !input.chars().any(char::is_alphabetic);
    (canonical_number_input(input, &EN_US).is_some() || (digits_only && matches!(us.value, Value::Number(_)))).then(|| format!("'{input}"))
}

/// The automatic formats a typed date or time gets, by kind.
const DATE_FORMATS: [&str; 5] = ["m/d/yyyy", "yyyy-mm-dd", "d-mmm-yy", "d-mmm", "mmm-yy"];
const TIME_FORMATS: [&str; 4] = ["h:mm", "h:mm:ss", "h:mm AM/PM", "h:mm:ss AM/PM"];

/// What kind of value an automatic format shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FormatKind {
    Other,
    Date,
    Time,
    DateTime,
    Elapsed,
}

fn format_kind(format: Option<&str>) -> FormatKind {
    match format {
        Some(f) if DATE_FORMATS.contains(&f) => FormatKind::Date,
        Some(f) if TIME_FORMATS.contains(&f) => FormatKind::Time,
        Some("m/d/yyyy h:mm") => FormatKind::DateTime,
        Some("[h]:mm:ss") => FormatKind::Elapsed,
        _ => FormatKind::Other,
    }
}

/// Every canonical en-US spelling of a serial for [`canonical_typed_input`]: its time of day, its
/// date where that day exists in the date system (serial 0 is 1 January 1904 in the 1904 system,
/// but no day in the 1900 system), the date with each time (midnight included), the elapsed
/// hours, and the plain number. The caller picks by format, so the order doesn't decide.
fn spellings(n: f64, sys: DateSystem) -> Vec<String> {
    const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut out = Vec::new();
    if let Some(dt) = crate::date::datetime_from_serial(sys, n) {
        let (y, m, d) = (dt.year, dt.month, dt.day);
        let mon = MON.get(m.saturating_sub(1) as usize).copied().unwrap_or("Jan");
        let (h, mi, s) = (dt.hour, dt.minute, dt.second);
        let (h12, ap) = (if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" });
        // Seconds with any fraction the serial carries (`10:30:15,5` in de-DE is `10:30:15.5`).
        let ms = dt.milli;
        let sec = if ms == 0 { format!("{s:02}") } else { format!("{s:02}.{}", format!("{ms:03}").trim_end_matches('0')) };
        let times = [format!("{h}:{mi:02}"), format!("{h}:{mi:02}:{sec}"), format!("{h12}:{mi:02} {ap}"), format!("{h12}:{mi:02}:{sec} {ap}")];
        out.extend(times.iter().cloned());
        let day_exists = n >= 1.0 || (sys == DateSystem::D1904 && n >= 0.0);
        if day_exists {
            let dates =
                [format!("{m}/{d}/{y}"), format!("{y:04}-{m:02}-{d:02}"), format!("{d}-{mon}-{y}"), format!("{d}-{mon}"), format!("{mon}-{y}")];
            out.extend(dates.iter().cloned());
            out.extend(dates.iter().flat_map(|date| times.iter().map(move |t| format!("{date} {t}"))));
        }
        let total = (n * 24.0).floor();
        out.push(format!("{total}:{mi:02}:{sec}"));
    }
    out.push(format!("{n}"));
    out
}

/// Numeric text as arithmetic coerces it ("1,000", "50%", "$3", "1/2/2020", "10:00"). en-US:
/// worksheet text coercion does not follow the region. The data conversion options don't apply
/// here: in Excel too, `="0123"+1` is 124 whatever they say.
pub fn parse_number_text(s: &str) -> Option<f64> {
    parse_number_text_in(s, DateSystem::D1900)
}

/// Like [`parse_number_text`], with date text read in the given workbook date system.
pub fn parse_number_text_in(s: &str, sys: DateSystem) -> Option<f64> {
    parse_numeric(s.trim(), sys, &EN_US, &DataConversion::default()).map(|(n, _)| n)
}

/// Whether typed cell input is meant as a formula: it starts with `=`, or, as Lotus 1-2-3 users
/// type it, with `+` or `-` and isn't a number on its own (`+5+4` is `=+5+4`, `-5` the number -5,
/// a lone `+` or `-` text). A leading space or apostrophe makes the input text. Callers parse
/// the formula; a `+` or `-` entry that doesn't parse (`--`) stays text, as in Excel. So does `+`
/// before a time (`+1:30`), while `-1:30` is a formula (rows 1 to 30), as Excel for the web does.
pub fn starts_formula(input: &str) -> bool {
    input.starts_with('=')
        || (input.len() > 1
            && input.starts_with(['+', '-'])
            && parse_number_text(input).is_none()
            && !input.strip_prefix('+').is_some_and(|time| time.contains(':') && parse_number_text(time).is_some()))
}

/// Text that Excel's "Number Stored as Text" check flags: it would be a number if typed (signs,
/// thousands separators, currency, percent, exponent, a parenthesised negative). Dates, times and
/// fractions kept as text are not flagged, as in Excel.
pub fn number_stored_as_text(s: &str) -> Option<f64> {
    let t = s.trim();
    // The same parentheses typed entry reads, accounting forms included: `$(5)`, `(5)%`.
    match parenthesized(t) {
        Some(inner) if inner.strip_prefix('$').map_or(inner.as_str(), str::trim_start).starts_with(['-', '+', '(']) => None,
        Some(inner) => parse_plain(&inner, &EN_US).map(|(n, _)| -n),
        None => parse_plain(t, &EN_US).map(|(n, _)| n),
    }
}

/// Parse regional numeric text, rejecting signed or nested accounting parentheses.
fn parse_numeric(t: &str, sys: DateSystem, r: &Region, conv: &DataConversion) -> Option<(f64, Option<&'static str>)> {
    // Parenthesised negatives: (100) = -100, and the accounting forms `$(100)` and `(5)%`.
    if let Some(inner) = parenthesized(t) {
        // Excel reads no sign and no nested parentheses inside: `(-5)`, `($-5)`, `((5))`.
        if inner.strip_prefix('$').map_or(inner.as_str(), str::trim_start).starts_with(['-', '+', '(']) {
            return None;
        }
        // A number the options keep as text is text, as in `parse_unparenthesised`.
        let parsed = match parse_plain(&inner, r) {
            // Currency, percent, separators and exponents bring their own formats.
            Some((n, format)) => conv.converts(&inner, -n, r).then(|| (n, format.or_else(|| conv.decimals_format(&inner)))),
            None => parse_fraction(&inner, r).map(|n| (n, Some("# ?/?"))),
        };
        return parsed.map(|(n, f)| (-n, f));
    }
    parse_unparenthesised(t, sys, r, conv)
}

/// Try regional numbers, mixed fractions and date/time text without accounting parentheses.
fn parse_unparenthesised(t: &str, sys: DateSystem, r: &Region, conv: &DataConversion) -> Option<(f64, Option<&'static str>)> {
    if t.is_empty() {
        return None;
    }
    if let Some((n, format)) = parse_plain(t, r) {
        // A number the options keep as text is text: it isn't a fraction or date either.
        if !conv.converts(t, n, r) {
            return None;
        }
        // Currency, percent, separators and exponents bring their own formats.
        return Some((n, format.or_else(|| conv.decimals_format(t))));
    }
    if let Some(res) = parse_fraction(t, r) {
        return Some((res, Some("# ?/?")));
    }
    if conv.convert_dates
        && let Some(res) = parse_datetime(t, sys, r)
    {
        return Some(res);
    }
    None
}

/// The number inside accounting parentheses, as plain text: `(5)` gives `5`. A dollar sign may
/// stand before them (`$(5)` reads as `($5)`) and a percent sign after them (`(5)%` reads as
/// `(5%)`), with spaces around either. The caller reads only a plain number or a fraction from it.
fn parenthesized(t: &str) -> Option<String> {
    let (currency, rest) = match t.strip_prefix('$') {
        Some(r) => ("$", r.trim_start()),
        None => ("", t),
    };
    let rest = rest.strip_prefix('(')?;
    let (body, percent) = match rest.strip_suffix(')') {
        Some(b) => (b, ""),
        None => (rest.strip_suffix('%')?.trim_end().strip_suffix(')')?, "%"),
    };
    Some(format!("{currency}{}{percent}", body.trim()))
}

/// Digit groups of an integer part, accepted when they follow the region's grouping.
fn groups_ok(groups: &[&str], grouping: Grouping) -> bool {
    let (Some(first), Some(last)) = (groups.first(), groups.last()) else { return false };
    if first.is_empty() || first.len() > 3 {
        return false;
    }
    // `1.5e3` in a region that groups with `.` is not 1 and 5e3: every group is digits.
    if !groups.iter().all(|g| g.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let thousands = groups.iter().skip(1).all(|g| g.len() == 3);
    match grouping {
        Grouping::None => false,
        Grouping::Thousands => thousands,
        // Indian: 12,34,567. The thousands pattern is read too.
        Grouping::Indian => {
            let middle = groups.get(1..groups.len().saturating_sub(1)).unwrap_or(&[]);
            thousands || (first.len() <= 2 && last.len() == 3 && middle.iter().all(|g| g.len() == 2))
        }
    }
}

/// Signs, currency, group separators, percent, exponent.
fn parse_plain(t: &str, r: &Region) -> Option<(f64, Option<&'static str>)> {
    let mut s = t;
    let mut neg = false;
    let mut currency = false;
    let mut percent = false;
    if let Some(rest) = s.strip_prefix('-') {
        neg = true;
        s = rest.trim_start();
    } else if let Some(rest) = s.strip_prefix('+') {
        s = rest.trim_start();
    }
    if r.currency_first() {
        if let Some(rest) = s.strip_prefix(r.currency) {
            currency = true;
            s = rest.trim_start();
            if !neg && let Some(rest2) = s.strip_prefix('-') {
                neg = true;
                s = rest2;
            }
        }
    } else if let Some(rest) = s.trim_end().strip_suffix(r.currency) {
        currency = true;
        s = rest.trim_end();
    }
    if let Some(rest) = s.strip_suffix('%') {
        percent = true;
        s = rest.trim_end();
    }
    // Excel reads `$5` and `5%` but not `$5%`.
    if s.is_empty() || currency && percent {
        return None;
    }
    // Where the decimal is not a point, a point is only valid as a group separator.
    if r.decimal != '.' && s.contains('.') && !r.is_group('.') {
        return None;
    }
    let has_sep = s.chars().any(|c| r.is_group(c));
    let digits: String = if has_sep {
        // Group separators must split the integer part into valid groups.
        let (int, frac) = s.split_once(r.decimal).map_or((s, None), |(a, b)| (a, Some(b)));
        let groups: Vec<&str> = int.split(|c| r.is_group(c)).collect();
        if !groups_ok(&groups, r.grouping) {
            return None;
        }
        let mut d = groups.concat();
        if let Some(f) = frac {
            d.push('.');
            d.push_str(f);
        }
        d
    } else if r.decimal == '.' {
        s.to_string()
    } else {
        s.replacen(r.decimal, ".", 1)
    };
    let b = digits.as_bytes();
    if !b.iter().all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return None;
    }
    if !b.first().is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
        return None;
    }
    let mut n: f64 = digits.parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    let sci = digits.contains(['e', 'E']);
    if percent {
        n /= 100.0;
    }
    if neg {
        n = -n;
    }
    let decimals = digits.contains('.');
    let fmt = if currency {
        Some(if decimals { r.currency_format } else { r.currency_format_int })
    } else if percent {
        Some(if decimals { "0.00%" } else { "0%" })
    } else if sci {
        Some("0.00E+00")
    } else if has_sep {
        Some(if decimals { "#,##0.00" } else { "#,##0" })
    } else {
        None
    };
    Some((n, fmt))
}

/// The whole part of a mixed fraction, with the region's separators (`1.000` is a thousand in
/// de-DE). Regions with a point decimal read it as before.
fn whole_part(s: &str, r: &Region) -> Option<f64> {
    if r.decimal == '.' {
        return plain_number(s, false);
    }
    match parse_plain(s, r)? {
        (n, None | Some("#,##0" | "#,##0.00")) => Some(n),
        _ => None,
    }
}

/// A plain ASCII number: digits, with an optional `.digits` fraction when `frac` is set. Rejects
/// `nan`, `inf`, signs and exponents that `f64::from_str` would accept, and digits too many for a
/// finite number (#2163).
fn plain_number(s: &str, frac: bool) -> Option<f64> {
    let (int, dec) = match s.split_once('.') {
        Some((i, d)) if frac => (i, Some(d)),
        _ => (s, None),
    };
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit());
    if !digits(int) || dec.is_some_and(|d| !digits(d)) {
        return None;
    }
    s.parse().ok().filter(|x: &f64| x.is_finite())
}

/// `1/2` (only with a whole part, else it's a date), `1 1/2`, `0 3/4`.
fn parse_fraction(t: &str, r: &Region) -> Option<f64> {
    let (whole, frac) = t.split_once(' ')?;
    let neg = whole.starts_with('-');
    let w = whole_part(whole.trim_start_matches('-'), r)?;
    let (a, b) = frac.trim().split_once('/')?;
    let a = plain_number(a, false)?;
    let b = plain_number(b, false)?;
    if b == 0.0 || !w.is_finite() {
        return None;
    }
    let v = w + a / b;
    if !v.is_finite() {
        return None;
    }
    Some(if neg { -v } else { v })
}

/// Strips an AM/PM word from a lowercase time: the region's, `am`/`pm`, or a bare `a`/`p`
/// after the time. CJK regions put the word before the time (`午後3:30`).
fn split_ampm(lower: &str, r: &Region) -> (String, Option<bool>) {
    let region_am = r.am_pm[0].to_lowercase();
    let region_pm = r.am_pm[1].to_lowercase();
    let words: [(&str, bool); 4] = [(&region_am, false), (&region_pm, true), ("am", false), ("pm", true)];
    for (w, pm) in words {
        // Only a non-ASCII word (`午後`) may come first.
        let stripped = lower.strip_suffix(w).or_else(|| if w.is_ascii() { None } else { lower.strip_prefix(w) });
        if let Some(b) = stripped {
            return (b.trim().to_string(), Some(pm));
        }
    }
    if let Some(b) = lower.strip_suffix('a') {
        return (b.trim().to_string(), Some(false));
    }
    if let Some(b) = lower.strip_suffix('p') {
        return (b.trim().to_string(), Some(true));
    }
    (lower.to_string(), None)
}

/// Time part: `h:mm`, `h:mm:ss`, `h:mm:ss.000`, `h AM`, with optional AM/PM.
fn parse_time(t: &str, r: &Region) -> Option<(f64, bool, bool)> {
    let lower = t.trim().to_lowercase();
    let (body, ampm) = split_ampm(&lower, r);
    let body = if r.time_sep == ':' { body } else { body.replace(r.time_sep, ":") };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() == 1 && ampm.is_none() {
        return None;
    }
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.starts_with('+')) {
        return None;
    }
    let mut h = plain_number(parts.first()?, false)?;
    let m = parts.get(1).map_or(Some(0.0), |p| plain_number(p, false))?;
    let s = match parts.get(2) {
        None => 0.0,
        Some(p) if r.decimal == '.' => plain_number(p, true)?,
        Some(p) => plain_number(&p.replacen(r.decimal, ".", 1), true)?,
    };
    if m >= 60.0 || s >= 60.0 || h < 0.0 || m < 0.0 || s < 0.0 {
        return None;
    }
    if let Some(pm) = ampm {
        if !(0.0..=12.0).contains(&h) {
            return None;
        }
        if h == 12.0 {
            h = 0.0;
        }
        if pm {
            h += 12.0;
        }
    } else if h >= 10000.0 {
        return None;
    }
    Some((time_fraction(h, m, s), parts.len() == 3, ampm.is_some()))
}

/// A two-digit year is 20xx below 30, else 19xx.
fn full_year(y: i64, digits: usize) -> i64 {
    if digits <= 2 { if y < 30 { 2000 + y } else { 1900 + y } } else { y }
}

/// Words that join the parts of a long date in some regions (`25 de septiembre de 2026`).
fn is_connector(w: &str, r: &Region) -> bool {
    let w = w.to_lowercase();
    (matches!(r.tag, "es-ES" | "pt-BR" | "pt-PT") && matches!(w.as_str(), "de" | "del")) || (r.tag == "ru-RU" && matches!(w.as_str(), "г" | "г."))
}

/// Read regional numeric or named-month dates into a workbook-system serial and canonical format.
fn parse_date(t: &str, sys: DateSystem, r: &Region) -> Option<(f64, &'static str)> {
    let t = t.trim().trim_end_matches(',');
    let num = |s: &str| {
        let s = s.trim();
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok()
    };
    let month_name = |s: &str| r.month_from_name(s);
    let seps: &[char] = &['/', '-', '.'];
    let parts: Vec<&str> = t.split(seps).collect();
    if parts.len() == 3 {
        let (a, b, c) = (parts.first()?.trim(), parts.get(1)?.trim(), parts.get(2)?.trim());
        // Year first: ISO yyyy-mm-dd or yyyy/mm/dd.
        if a.len() == 4
            && let (Some(y), Some(m), Some(d)) = (num(a), num(b), num(c))
        {
            // A year-first region typing its own short date keeps the system short date.
            let own = r.date_order == DateOrder::Ymd && t.contains(r.date_sep) && r.date_sep != '-';
            let fmt = if own { "m/d/yyyy" } else { "yyyy-mm-dd" };
            return valid_ymd(sys, y, m, d).map(|s| (s, fmt));
        }
        if let (Some(x), Some(y), Some(z)) = (num(a), num(b), num(c)) {
            let (m, d, yy, ydigits) = match r.date_order {
                DateOrder::Mdy => (x, y, z, c.len()),
                DateOrder::Dmy => (y, x, z, c.len()),
                DateOrder::Ymd => (y, z, x, a.len()),
            };
            return valid_ymd(sys, full_year(yy, ydigits), m, d).map(|s| (s, "m/d/yyyy"));
        }
        // 4-Mar-2026
        if let (Some(d), Some(m), Some(y)) = (num(a), month_name(b), num(c)) {
            return valid_ymd(sys, full_year(y, c.len()), m as i64, d).map(|s| (s, "d-mmm-yy"));
        }
    }
    if parts.len() == 2 {
        let (a, b) = (parts.first()?.trim(), parts.get(1)?.trim());
        // A date without a year is in the current year (what Excel does). A name is accepted
        // with a day or a year.
        if let (Some(x), Some(y)) = (num(a), num(b)) {
            let (m, d) = match r.date_order {
                DateOrder::Dmy => (y, x),
                DateOrder::Mdy | DateOrder::Ymd => (x, y),
            };
            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                return valid_ymd(sys, current_year(), m, d).map(|s| (s, "d-mmm"));
            }
            // month/yyyy (and yyyy/month in year-first regions).
            if b.len() == 4 && (1..=12).contains(&x) {
                return valid_ymd(sys, y, x, 1).map(|s| (s, "mmm-yy"));
            }
            if a.len() == 4 && r.date_order == DateOrder::Ymd && (1..=12).contains(&y) {
                return valid_ymd(sys, x, y, 1).map(|s| (s, "mmm-yy"));
            }
        }
        if let (Some(d), Some(m)) = (num(a), month_name(b)) {
            return valid_ymd(sys, current_year(), m as i64, d).map(|s| (s, "d-mmm"));
        }
        if let (Some(m), Some(y)) = (month_name(a), num(b)) {
            return valid_ymd(sys, full_year(y, b.len()), m as i64, 1).map(|s| (s, "mmm-yy"));
        }
    }
    // "Mar 4, 2026" / "March 4 2026" / "4 March 2026" / "25 de septiembre de 2026" / "25. září 2026"
    let day_dot = r.date_sep == '.';
    let words: Vec<&str> = t.split([' ', ',']).filter(|w| !w.is_empty() && !is_connector(w, r)).collect();
    if let [w0, w1, w2] = words.as_slice() {
        let num_w = |w: &str| if day_dot { num(w.trim_end_matches('.')) } else { num(w) };
        // Two-digit years follow the same 2029 rule as the dashed forms above.
        let year_w = |w: &str| num_w(w).map(|y| full_year(y, w.trim_end_matches('.').len()));
        if let (Some(m), Some(d), Some(y)) = (month_name(w0), num_w(w1), year_w(w2)) {
            return valid_ymd(sys, y, m as i64, d).map(|s| (s, "d-mmm-yy"));
        }
        if let (Some(d), Some(m), Some(y)) = (num_w(w0), month_name(w1), year_w(w2)) {
            return valid_ymd(sys, y, m as i64, d).map(|s| (s, "d-mmm-yy"));
        }
    }
    None
}

fn valid_ymd(sys: DateSystem, y: i64, m: i64, d: i64) -> Option<f64> {
    // Dates before 1900 stay text (`DATE()` would add 1900 to such a year).
    if !(1..=12).contains(&m) || d < 1 || y < 1900 {
        return None;
    }
    let max = crate::date::days_in_month_in(sys, y as i32, m as u32) as i64;
    if d > max {
        return None;
    }
    serial_from_ymd(sys, y, m, d)
}

/// The year used for dates typed without one, from the system clock (browser clock on wasm).
/// Falls back to 2026 only when no clock is available.
pub fn current_year() -> i64 {
    if let Some(ms) = crate::date::unix_now_ms() {
        let days = (ms / 86_400_000.0).floor() as i64;
        return crate::date::civil_from_days(days).0 as i64;
    }
    2026
}

/// Read regional dates, times or bounded date/time tails without quadratic prefix retries.
fn parse_datetime(t: &str, sys: DateSystem, r: &Region) -> Option<(f64, Option<&'static str>)> {
    if let Some((tf, secs, ampm)) = parse_time(t, r) {
        let f = match (secs, ampm) {
            // 24 hours or more: elapsed hours, so 25:00 shows as 25:00:00, not 1:00.
            _ if tf >= 1.0 => "[h]:mm:ss",
            (false, false) => "h:mm",
            (true, false) => "h:mm:ss",
            (false, true) => "h:mm AM/PM",
            (true, true) => "h:mm:ss AM/PM",
        };
        return Some((tf, Some(f)));
    }
    if let Some((d, f)) = parse_date(t, sys, r) {
        return Some((d, Some(f)));
    }
    // date + time: split at the last space(s) before a time-looking tail. Only splits where the
    // tail could be a time are tried: a long tail can't parse, so this stays linear in the text
    // instead of reparsing every prefix for every space (one long text field quadratic).
    for (i, _) in t.match_indices(' ') {
        let Some(b) = t.get(i + 1..) else { continue };
        let bytes = b.as_bytes();
        let time_start = bytes.first().is_some_and(u8::is_ascii_digit) || r.am_pm.iter().any(|word| !word.is_ascii() && b.starts_with(word));
        if b.len() > 36 || !time_start || !b.contains(r.time_sep) {
            continue;
        }
        if let (Some((d, _)), Some((tf, _, _))) = (t.get(..i).and_then(|a| parse_date(a, sys, r)), parse_time(b, r)) {
            return Some((d + tf, Some("m/d/yyyy h:mm")));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Parsed {
        parse_input(s, DateSystem::D1900)
    }

    /// #2163: digits too many for a finite number don't make one (∞/∞ was NaN).
    #[test]
    fn overlong_digits_stay_text() {
        let big = "9".repeat(400);
        for s in [format!("1 {big}/{big}"), format!("1 {big}/2"), format!("1 1/{big}0"), format!("{big}:00"), format!("1:00:{big}.5")] {
            assert_eq!(p(&s).value, Value::text(s.as_str()), "{s}");
            assert_eq!(parse_number_text(&s), None, "{s}");
        }
        assert_eq!(parse_number_text("1 1/2"), Some(1.5));
    }

    #[test]
    fn overlong_time_fields_stay_text() {
        // #2168: all-digit field lengths are gated before allocation/derivation,
        // so hostile strings never spin the time-derivation machinery.
        let big = "9".repeat(500);
        for s in [format!("{big}:00"), format!("1:00:{big}"), format!("{big}:{big}:{big}"), format!("1:0{big}"), format!("00:00:{big}.1")] {
            assert_eq!(p(&s).value, Value::text(s.as_str()), "{s}");
            assert_eq!(parse_number_text(&s), None, "{s}");
        }
        // Within the gate, times still work.
        assert_eq!(p("01:02:03").value, Value::number(3.0 / 86_400.0 + 1.0 / 24.0 + 2.0 / 1440.0));
        assert_eq!(parse_number_text("13:14:15"), Some(0.5515625));
    }

    #[test]
    fn non_digit_time_and_fraction_parts_stay_text() {
        for s in ["1:nan", "nan:30", "1:30:NaN", "1 nan/2", "1 1/nan", "inf:00", "1e1:00", "+5:00"] {
            assert_eq!(p(s).value, Value::text(s), "{s}");
        }
    }

    #[test]
    fn signed_date_parts_stay_text() {
        for s in ["+3/4/2026", "3/+4/2026", "3/4/+2026", "1/1/2020 +5:00"] {
            assert_eq!(p(s).value, Value::text(s), "{s}");
        }
        assert_eq!(p("3/4/2026").value, Value::Number(46085.0));
    }

    #[test]
    fn month_name_short_year() {
        for s in ["Mar 4, 26", "Mar 4 26", "March 4 26", "4 March 26", "Mar 4, 2026"] {
            assert_eq!(p(s).value, Value::Number(46085.0), "{s}");
        }
        assert_eq!(p("Mar 4, 99").value, p("Mar 4, 1999").value);
        assert_eq!(p("Mar 4, 1776").value, Value::text("Mar 4, 1776"));
        assert_eq!(p("Feb 30, 26").value, Value::text("Feb 30, 26"));
    }

    #[test]
    fn numbers() {
        assert_eq!(p("42").value, Value::Number(42.0));
        assert_eq!(p("-3.5").value, Value::Number(-3.5));
        assert_eq!(p("1,234").format, Some("#,##0"));
        assert_eq!(p("1,234").value, Value::Number(1234.0));
        assert_eq!(p("1,23").value, Value::text("1,23"));
        assert_eq!(p("12%").value, Value::Number(0.12));
        assert_eq!(p("$1,200.50").value, Value::Number(1200.5));
        assert_eq!(p("$1,200.50").format, Some("\"$\"#,##0.00"));
        assert_eq!(p("(100)").value, Value::Number(-100.0));
        assert_eq!(p("1e3").value, Value::Number(1000.0));
        assert_eq!(p("1 1/2").value, Value::Number(1.5));
        assert_eq!(p(".5").value, Value::Number(0.5));
    }

    /// Observed in Excel 365 (en-US): typed entry, VALUE and `--"text"` agree.
    #[test]
    fn accounting_parentheses() {
        let accepted: [(&str, f64, Option<&str>); 22] = [
            ("$(5)", -5.0, Some("\"$\"#,##0")),
            ("$ (5)", -5.0, Some("\"$\"#,##0")),
            ("$( 5 )", -5.0, Some("\"$\"#,##0")),
            ("$ ( 1,234 )", -1234.0, Some("\"$\"#,##0")),
            ("$(1,234)", -1234.0, Some("\"$\"#,##0")),
            ("$(1,000.50)", -1000.5, Some("\"$\"#,##0.00")),
            ("$(1,234.)", -1234.0, Some("\"$\"#,##0.00")),
            ("$(.5)", -0.5, Some("\"$\"#,##0.00")),
            ("$(0)", 0.0, Some("\"$\"#,##0")),
            (" $(5) ", -5.0, Some("\"$\"#,##0")),
            ("($5)", -5.0, Some("\"$\"#,##0")),
            ("( $ 1,234 )", -1234.0, Some("\"$\"#,##0")),
            ("(5)", -5.0, None),
            ("( 5 )", -5.0, None),
            ("(1,234.5)", -1234.5, Some("#,##0.00")),
            ("(1e-3)", -0.001, Some("0.00E+00")),
            ("(5)%", -0.05, Some("0%")),
            ("( 5 ) %", -0.05, Some("0%")),
            ("(5%)", -0.05, Some("0%")),
            ("(5.)%", -0.05, Some("0.00%")),
            ("(1,234)%", -12.34, Some("0%")),
            ("(1 1/2)", -1.5, Some("# ?/?")),
        ];
        for (s, n, f) in accepted {
            assert_eq!(p(s), Parsed { value: Value::Number(n), format: f }, "{s}");
            assert_eq!(parse_number_text(s), Some(n), "{s}");
        }
        for s in [
            "$5%",
            "$(5%)",
            "$(5)%",
            "($5%)",
            "($5)%",
            "$ ( 5 ) %",
            "(5)%%",
            "(5%)%",
            "((5))",
            "(-5)",
            "(+5)",
            "($-5)",
            "($ -5)",
            "($+5)",
            "(-$5)",
            "$(-5)",
            "$ (-5)",
            "$(+5)",
            "-(5)",
            "-$(5)",
            "+$(5)",
            "$+(5)",
            "$$(5)",
            "$ $(5)",
            "$((5))",
            "($(5))",
            "(-1 1/2)",
            "()",
            "$()",
            "(5)$",
            "$(5)$",
            "(5)(5)",
            "$(5)0",
            "(5)e3",
            "(5)-",
            "(5-)",
            "$(5-)",
            "$(5",
            "$5)",
            "(5",
            "$(1,23)",
            "$(,5)",
            "(5e)",
            "(1/2)",
            "$(1/2)",
            "(3/4/2026)",
            "$(3/4/2026)",
            "(10:30)",
            "$(10:30)",
        ] {
            assert_eq!(p(s).value, Value::text(s), "{s}");
            assert_eq!(parse_number_text(s), None, "{s}");
        }
    }

    #[test]
    fn deeply_nested_parentheses_do_not_overflow() {
        // #2180: coercion used to recurse once per parenthesis and overflow the stack. Excel reads
        // one pair only, so nesting is text now, and it is rejected without recursing.
        let depth = 100_000;
        let s = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(parse_number_text(&s), None);
        assert_eq!(p(&s).value, Value::text(s.as_str()));
        let odd = format!("{}1{}", "(".repeat(depth + 1), ")".repeat(depth + 1));
        assert_eq!(parse_number_text(&odd), None);
        let unbalanced = format!("{}1{}", "(".repeat(depth), ")".repeat(depth - 1));
        assert_eq!(parse_number_text(&unbalanced), None);
        // A single pair still reads.
        assert_eq!(parse_number_text("(100)"), Some(-100.0));
        assert_eq!(parse_number_text("( $1,200.50 )"), Some(-1200.5));
        assert_eq!(parse_number_text("()"), None);
    }

    #[test]
    fn texts_and_specials() {
        assert_eq!(p("hello").value, Value::text("hello"));
        assert_eq!(p("'123").value, Value::text("123"));
        assert_eq!(p("true").value, Value::Bool(true));
        assert_eq!(p("#N/A").value, Value::Error(CellError::NA));
        assert_eq!(p("e").value, Value::text("e"));
        assert_eq!(p("-").value, Value::text("-"));
        assert_eq!(p("1.2.3.4").value, Value::text("1.2.3.4"));
    }

    #[test]
    fn a_leading_sign_starts_a_formula_unless_the_entry_is_a_number() {
        // #2023: Excel reads `+5+4` as `=+5+4`, as Lotus 1-2-3 did.
        for s in ["=1", "=", "+5+4", "-5+4", "--5", "+-5", "-.5*2", "-3/4", "+A1", "-SUM(1,2)", "+(5+4)", "-abc", "--", "-1:30", "+1/30", "-1/30"] {
            assert!(starts_formula(s), "{s}");
        }
        // Signed numbers, percentages and currency stay numbers; a lone sign, a leading space or
        // apostrophe, `+` before a time and other text stay text.
        for s in ["+5", "-5", "+5%", "-$5", "-1e3", "+.5", "-1,234.5", "+", "-", " +5+4", "'+5+4", "5+4", "", "a-b", "+1:30", "+0:30:15"] {
            assert!(!starts_formula(s), "{s}");
        }
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(p("10/7/2026").value, Value::Number(46302.0));
        assert_eq!(p("2026-10-07").value, Value::Number(46302.0));
        assert_eq!(p("7-Oct-2026").value, Value::Number(46302.0));
        assert_eq!(p("Oct 7, 2026").value, Value::Number(46302.0));
        assert_eq!(p("2/30/2026").value, Value::text("2/30/2026"));
        assert_eq!(p("7/4/1776").value, Value::text("7/4/1776"));
        assert_eq!(p("1776-07-04").value, Value::text("1776-07-04"));
        assert_eq!(p("4-Jul-1776").value, Value::text("4-Jul-1776"));
        assert_eq!(p("12/31/1899").value, Value::text("12/31/1899"));
        assert_eq!(p("1/1/1900").value, Value::Number(1.0));
        assert_eq!(p("12:00").value, Value::Number(0.5));
        assert_eq!(p("6:00 PM").value, Value::Number(0.75));
        assert_eq!(p("12:00 AM").value, Value::Number(0.0));
        assert_eq!(p("10/7/2026 18:00").value, Value::Number(46302.75));
        assert_eq!(p("25:00").value, Value::Number(25.0 / 24.0));
        assert_eq!(p("25:00").format, Some("[h]:mm:ss"));
        assert_eq!(p("23:59").format, Some("h:mm"));
    }

    /// A value under the given conversion options.
    fn conv_value(s: &str, conv: DataConversion) -> Value {
        parse_input_with(s, DateSystem::D1900, &conv).value
    }

    #[test]
    fn data_conversion_defaults_and_leading_zeros() {
        let with = conv_value;
        let all = DataConversion::default();
        // The default converts as before.
        assert!(all.all());
        assert_eq!(with("0123", all), Value::Number(123.0));
        assert_eq!(with("1244121406E6", all), Value::Number(1.244121406e15));
        assert_eq!(with("12345678901234567890", all), Value::Number(12345678901234567890.0));
        assert_eq!(p("124412140710"), parse_input_with("124412140710", DateSystem::D1900, &all));

        let zeros = DataConversion { remove_leading_zeros: false, ..all };
        for kept in ["0123", "00", "-0123", "$0123", "0,123", "012.5", "(0123)"] {
            assert_eq!(with(kept, zeros), Value::text(kept), "{kept}");
        }
        assert_eq!(with("0", zeros), Value::Number(0.0));
        assert_eq!(with("0.5", zeros), Value::Number(0.5));
        assert_eq!(with("-0.25", zeros), Value::Number(-0.25));
        assert_eq!(with("120", zeros), Value::Number(120.0));
        // Only numbers: dates and times with leading zeros still convert.
        assert_eq!(with("01:30", zeros), Value::Number(1.5 / 24.0));
        assert_eq!(with("2026-01-05", zeros), p("2026-01-05").value);
    }

    #[test]
    fn data_conversion_digits_around_e() {
        let with = conv_value;
        let all = DataConversion::default();
        let e = DataConversion { digits_around_e: false, ..all };
        for kept in ["1244121406E6", "1144121408E7", "1e3", "1.5E-3", "-2E+5"] {
            assert_eq!(with(kept, e), Value::text(kept), "{kept}");
        }
        assert_eq!(with("1244121406FB", e), Value::text("1244121406FB"));
        assert_eq!(with("720.0", e), Value::Number(720.0));
    }

    #[test]
    fn data_conversion_long_numbers() {
        let with = conv_value;
        let all = DataConversion::default();
        // Box off with the default limit (11): nothing is cut short or shown in scientific
        // notation; the 12-digit part codes of a CAD/CAM cut list stay text, exactly as written.
        let off = DataConversion { keep_first_15_digits: false, ..all };
        assert!(!off.all());
        assert_eq!(off.long_number_digits, GENERAL_DIGITS);
        let ids = DataConversion { keep_first_15_digits: false, long_number_digits: 11, ..all };
        assert_eq!(off, ids);
        // Within 11 digits, what General would still show in scientific notation or rounded stays
        // text too.
        for kept in ["-12345678901", "0.00001", "0.0000123", "-0.00005", "12345.678901", "-9999999999.9"] {
            assert_eq!(with(kept, off), Value::text(kept), "{kept}");
        }
        for converted in ["-1234567890", "0.0001", "99999999999", "1234.5678", "0"] {
            assert!(with(converted, off).is_number(), "{converted}");
        }
        // Excel's unchecked box stops at 15: a limit of 15 allows scientific display up to 15
        // digits and still never loses one.
        let excel_off = DataConversion { keep_first_15_digits: false, long_number_digits: 15, ..all };
        assert_eq!(with("1234567890123456", excel_off), Value::text("1234567890123456"));
        assert_eq!(with("123456789012345", excel_off), Value::Number(123456789012345.0));
        assert_eq!(with("0.00001", excel_off), Value::Number(0.00001));
        for kept in ["124412140710", "114412140641", "000000000012", "1,244,121,407,10", "12345678901.5", "-124412140710"] {
            assert_eq!(with(kept, ids), Value::text(kept), "{kept}");
        }
        assert_eq!(with("12345678901", ids), Value::Number(12345678901.0));
        assert_eq!(with("2320.0", ids), Value::Number(2320.0));
        // The limit counts the mantissa only; the exponent is the E option's business.
        assert_eq!(with("1.5E+20", ids), Value::Number(1.5e20));
        // The limit only counts while the box is off.
        assert_eq!(with("124412140710", DataConversion { long_number_digits: 11, ..all }), Value::Number(124412140710.0));
        // Out-of-range limits (a hand-edited prefs.json) are held to 1–15.
        let wild = |n| DataConversion { keep_first_15_digits: false, long_number_digits: n, ..all };
        assert_eq!(with("1234567890123456", wild(200)), Value::text("1234567890123456"));
        assert_eq!(with("7", wild(0)), Value::Number(7.0));
        assert_eq!(with("12", wild(0)), Value::text("12"));
    }

    /// Accounting parentheses are a minus sign: both spellings of a negative number decide the same,
    /// so a file saved with the other one reads back as it was.
    #[test]
    fn data_conversion_reads_both_spellings_of_a_negative_alike() {
        let off = DataConversion { keep_first_15_digits: false, ..DataConversion::default() };
        assert_eq!(conv_value("12345678901", off), Value::Number(12345678901.0));
        for kept in ["(12345678901)", "-12345678901", "(0.00001)", "(1234567.8901)", "(123456.7891)", "-123456.7891"] {
            assert_eq!(conv_value(kept, off), Value::text(kept), "{kept}");
        }
        for digits in ["1234567890", "0.0001", "1234.5678", "5"] {
            let (paren, minus) = (conv_value(&format!("({digits})"), off), conv_value(&format!("-{digits}"), off));
            assert!(paren.is_number() && paren == minus, "{digits}: {paren:?} and {minus:?}");
        }
    }

    /// The options read a region's own marks: the digits before its decimal mark are what may have
    /// leading zeros.
    #[test]
    fn kept_text_is_recognised_in_the_region_it_was_typed_in() {
        let de = crate::region::find("de-DE").unwrap();
        let keeps = |s: &str, r: &Region, conv| keeps_as_text(s, DateSystem::D1900, r, &conv);
        let zeros = DataConversion { remove_leading_zeros: false, ..DataConversion::default() };
        for s in ["007,50", "0042", "-007,50", "(007,50)", "007 €"] {
            assert!(keeps(s, de, zeros), "{s}");
            assert!(!keeps(s, de, DataConversion::default()), "{s} converts with the defaults");
        }
        // Numbers without leading zeros convert; text and dates aren't the options' business.
        for s in ["0,5", "7,50", "1.234,5", "abc", "05.12.2026"] {
            assert!(!keeps(s, de, zeros), "{s}");
        }
        let long = DataConversion { keep_first_15_digits: false, ..DataConversion::default() };
        assert!(keeps("1.234.567.890,12", de, long));
        assert!(!keeps("1.234.567,12", de, long));
        assert!(keeps("007.50", &EN_US, zeros));
    }

    #[test]
    fn data_conversion_leaves_apostrophes_and_arithmetic() {
        let with = conv_value;
        // A leading apostrophe and arithmetic coercion are unaffected.
        let none = DataConversion {
            remove_leading_zeros: false,
            keep_first_15_digits: false,
            long_number_digits: 1,
            digits_around_e: false,
            remove_trailing_zeros: false,
            convert_dates: false,
        };
        assert_eq!(with("'5", none), Value::text("5"));
        assert_eq!(with("TRUE", none), Value::Bool(true));
        assert_eq!(parse_number_text("0123"), Some(123.0));
        assert_eq!(parse_number_text("1E3"), Some(1000.0));
    }

    #[test]
    fn trailing_zeros_kept_when_not_removed() {
        let on = DataConversion { remove_trailing_zeros: false, ..DataConversion::default() };
        let with = |s: &str, conv: &DataConversion| parse_input_with(s, DateSystem::D1900, conv);
        // Trailing decimal zeros get a format that shows them; the value is the same number.
        for (input, n, format) in [
            ("720.0", 720.0, "0.0"),
            ("3.10", 3.1, "0.00"),
            ("-0.50", -0.5, "0.00"),
            ("+1.0", 1.0, "0.0"),
            (".50", 0.5, "#.00"),
            ("-.50", -0.5, "#.00"),
            ("(720.0)", -720.0, "0.0"),
            ("0.000000000000000", 0.0, "0.000000000000000"),
        ] {
            assert_eq!(with(input, &on), Parsed { value: Value::Number(n), format: Some(format) }, "{input}");
        }
        // Nothing to keep, or more decimals than a format can show: General, as before.
        // Neither do more than 15 significant digits, which a number format would round.
        for (input, n) in [
            ("720", 720.0),
            ("720.5", 720.5),
            ("720.", 720.0),
            ("0.0000000000000000", 0.0),
            ("1000000000000001.0", 1000000000000001.0),
            ("123456789012.34560", 123456789012.3456),
        ] {
            assert_eq!(with(input, &on), Parsed { value: Value::Number(n), format: None }, "{input}");
        }
        assert_eq!(with("123456789012345.0", &on).format, Some("0.0"), "15 digits are shown in full");
        assert_eq!(with("10000000000000000.0", &on).format, Some("0.0"), "zeros at the end aren't significant");
        // The format doesn't make the entry anything but a bare number; a sign of its own does.
        assert!(with("8.0", &on).is_bare_number() && with("8", &on).is_bare_number());
        for own in ["$8.0", "8.0%", "1,008.0", "8:00", "text", ""] {
            assert!(!with(own, &on).is_bare_number(), "{own}");
        }
        // Inputs with their own format keep it.
        assert_eq!(with("$1.50", &on).format, Some("\"$\"#,##0.00"));
        assert_eq!(with("1,234.50", &on).format, Some("#,##0.00"));
        assert_eq!(with("12.50%", &on).format, Some("0.00%"));
        assert_eq!(with("1.50E+3", &on).format, Some("0.00E+00"));
        // Removed by default, as in Excel; keeping them is one of the conversions "all" turns off.
        assert_eq!(p("720.0"), Parsed { value: Value::Number(720.0), format: None });
        assert!(!on.all());
    }

    #[test]
    fn dates_and_times_stay_text_when_not_converted() {
        let off = DataConversion { convert_dates: false, ..DataConversion::default() };
        let with = |s: &str| parse_input_with(s, DateSystem::D1900, &off);
        // Converted by default: `2.6.70` is 6 February 1970 (m.d.yy), as en-US reads it.
        assert_eq!(p("2.6.70"), Parsed { value: Value::Number(25605.0), format: Some("m/d/yyyy") });
        for kept in [
            "2.6.70",
            "3/4/2026",
            "2026-03-04",
            "4-Mar-2026",
            "Mar 4, 2026",
            "4 March 2026",
            "Mar-26",
            "1/2",
            "10:30",
            "10:30:15 PM",
            "25:00",
            "10/7/2026 18:00",
            " 3/4/2026 ",
        ] {
            assert!(p(kept).value.is_number(), "{kept} converts by default");
            assert_eq!(with(kept), Parsed { value: Value::text(kept), format: None }, "{kept}");
        }
        // Numbers, fractions and the other kinds of entry are unaffected.
        assert_eq!(with("720"), p("720"));
        assert_eq!(with("1 1/2"), p("1 1/2"));
        assert_eq!(with("$1,234.50"), p("$1,234.50"));
        assert_eq!(with("12.5%"), p("12.5%"));
        assert_eq!(with("TRUE").value, Value::Bool(true));
        // Arithmetic still reads date text, as it reads `0123` whatever the options say.
        assert_eq!(parse_number_text("3/4/2026"), p("3/4/2026").value.as_f64());
        assert!(!off.all());
    }

    #[test]
    fn data_conversion_json() {
        // Prefs saved before the options existed (or with some missing) get Excel's defaults.
        let old: DataConversion = serde_json::from_str("{}").unwrap();
        assert_eq!(old, DataConversion::default());
        let some: DataConversion = serde_json::from_str(r#"{"digitsAroundE": false, "keepFirst15Digits": false, "longNumberDigits": 11}"#).unwrap();
        assert_eq!(
            some,
            DataConversion {
                remove_leading_zeros: true,
                keep_first_15_digits: false,
                long_number_digits: 11,
                digits_around_e: false,
                remove_trailing_zeros: true,
                convert_dates: true
            }
        );
        assert_eq!(
            serde_json::to_value(some).unwrap(),
            serde_json::json!({"removeLeadingZeros": true, "keepFirst15Digits": false, "longNumberDigits": 11, "digitsAroundE": false, "removeTrailingZeros": true, "convertDates": true})
        );
    }

    #[test]
    fn fictitious_1900_02_29() {
        // Excel accepts 29 February 1900 (serial 60) and keeps 1 March 1900 at 61.
        assert_eq!(p("2/29/1900").value, Value::Number(60.0));
        assert_eq!(p("1900-02-29").value, Value::Number(60.0));
        assert_eq!(p("29-Feb-1900").value, Value::Number(60.0));
        assert_eq!(p("2/28/1900").value, Value::Number(59.0));
        assert_eq!(p("3/1/1900").value, Value::Number(61.0));
        assert_eq!(p("2/29/1901").value, Value::text("2/29/1901"));
        assert_eq!(p("2/30/1900").value, Value::text("2/30/1900"));
        // The 1904 system starts after it.
        assert_eq!(parse_input("2/29/1900", DateSystem::D1904).value, Value::text("2/29/1900"));
        assert_eq!(parse_input("2/29/1904", DateSystem::D1904).value, Value::Number(59.0));
    }

    /// Parse synthetic text in a named registry region using the 1900 date system.
    #[test]
    /// Typed regional dates and times reach the canonical reader as the same value.
    fn typed_regional_entries_are_respelled_for_the_canonical_reader() {
        use crate::region::{all, find};
        let c = |s: &str, tag: &str| canonical_typed_input(s, DateSystem::D1900, find(tag).unwrap());
        assert_eq!(c("01/02/2024", "en-GB").as_deref(), Some("2/1/2024"));
        assert_eq!(c("13/02/2024", "en-GB").as_deref(), Some("2/13/2024"));
        assert_eq!(c("05.12.2026", "de-DE").as_deref(), Some("12/5/2026"));
        assert_eq!(c("1.234,5", "de-DE").as_deref(), Some("1,234.5"), "grouping kept, so #,##0 is inferred");
        assert_eq!(c("2/1/2024", "en-US"), None, "en-US needs nothing");
        assert_eq!(c("Total", "de-DE"), None);
        // A dollar amount where the currency isn't `$` is never read the en-US way.
        assert_eq!(c("$1.234", "es-ES").as_deref(), Some("'$1.234"));
        // A currency the canonical reader doesn't know keeps its value as a plain number, not a date.
        assert_eq!(c("3 €", "de-DE").as_deref(), Some("3"));
        assert_eq!(c("0,50 €", "de-DE").as_deref(), Some("0.5"));
        assert_eq!(c("£5", "en-GB").as_deref(), Some("5"));
        // Fractional seconds keep their value and time format.
        let t = c("10:30:15,5", "de-DE").unwrap();
        assert_eq!(parse_input(&t, DateSystem::D1900), parse_input_in("10:30:15,5", DateSystem::D1900, find("de-DE").unwrap()));
        // The first day of the 1904 system stays a date.
        let fr = find("fr-FR").unwrap();
        let t = canonical_typed_input("1 janvier 1904", DateSystem::D1904, fr).unwrap();
        assert_eq!(parse_input(&t, DateSystem::D1904), parse_input_in("1 janvier 1904", DateSystem::D1904, fr));
        // ... and midnight typed as a time stays a time there.
        let ja = find("ja-JP").unwrap();
        let t = canonical_typed_input("午前12:00", DateSystem::D1904, ja).unwrap();
        assert_eq!(parse_input(&t, DateSystem::D1904), parse_input_in("午前12:00", DateSystem::D1904, ja));
        // `.` groups in de-DE, so `1.5e3` isn't 1 and 5e3; `1,5e3` is the German spelling of 1500.
        assert_eq!(c("1.5e3", "de-DE").as_deref(), Some("'1.5e3"));
        assert_eq!(c("1,5e3", "de-DE").map(|t| parse_input(&t, DateSystem::D1900).value), Some(Value::Number(1500.0)));
        // Date-times in the 1904 system keep their date; midnight as a date-time keeps both parts.
        let t = canonical_typed_input("1 janvier 1904 12:00", DateSystem::D1904, fr).unwrap();
        assert_eq!(parse_input(&t, DateSystem::D1904), parse_input_in("1 janvier 1904 12:00", DateSystem::D1904, fr));
        let de = find("de-DE").unwrap();
        let t = c("05.12.2026 00:00", "de-DE").unwrap();
        assert_eq!(parse_input(&t, DateSystem::D1900), parse_input_in("05.12.2026 00:00", DateSystem::D1900, de));
        let inputs = [
            "01/02/2024",
            "1/2/24",
            "25.09.2026",
            "2026/1/2",
            "2026-01-02",
            "5/12",
            "3:30",
            "15:45:10",
            "3:30 PM",
            "3:30 p. m.",
            "午後3:30",
            "午前12:00",
            "0:00",
            "12:00",
            "24:00:00",
            "30:15:00",
            "01/02/2024 13:45",
            "01.01.1904",
            "01/01/1904",
            "1904-01-01",
            "1904-01-01 12:00",
            "01.01.1904 00:00",
            "05.12.2026 00:00",
            "1 janvier 1904",
            "1 janvier 1904 12:00",
            "10:30:15,5",
            "10:30:15.25",
            "1.234,5",
            "1 234,5",
            "1'234.5",
            "12,5 %",
            "4 mars 2026",
            "4-Mar-2026",
            "1.5e3",
            "1,5e3",
            "3 €",
            "0,50 €",
            "1.234,50 €",
            "£5",
            "R$ 5",
            "¥5",
            "₹5",
            "5 ₽",
            "5 Kč",
        ];
        for sys in [DateSystem::D1900, DateSystem::D1904] {
            for r in all() {
                for s in inputs {
                    let regional = parse_input_in(s, sys, r);
                    match canonical_typed_input(s, sys, r) {
                        // Forced text only where the region read text: a regional number or date is never lost.
                        Some(t) if t.starts_with('\'') => {
                            assert!(!matches!(regional.value, Value::Number(_)), "{s:?} in {} {sys:?} → {t:?}", r.tag)
                        }
                        Some(t) => {
                            let canonical = parse_input(&t, sys);
                            assert_eq!(canonical.value, regional.value, "{s:?} in {} {sys:?} → {t:?}", r.tag);
                            // The same kind of display: a date stays a date, a time a time, a date-time
                            // both, and a non-date (a currency) never becomes a date or time.
                            assert_eq!(format_kind(canonical.format), format_kind(regional.format), "{s:?} in {} {sys:?} → {t:?}", r.tag);
                        }
                        // Unchanged: both readers agree, or the region reads text that the canonical reader
                        // reads unambiguously by its words (`4-Mar-2026`).
                        None => assert!(
                            parse_input(s, sys) == regional || (s.chars().any(char::is_alphabetic) && matches!(regional.value, Value::Text(_))),
                            "{s:?} in {} {sys:?}",
                            r.tag
                        ),
                    }
                }
            }
        }
    }

    fn pin(region: &str, s: &str) -> Parsed {
        parse_input_in(s, DateSystem::D1900, crate::region::find(region).unwrap())
    }

    #[test]
    /// Keep canonical parsing identical when the explicit region is en-US.
    fn en_us_is_unchanged_by_the_region_parameter() {
        for s in [
            "1,234.5",
            "$3",
            "3$",
            "9/25/2026",
            "25/09/2026",
            "Sept 25, 2026",
            "25 de septiembre de 2026",
            "Mar. 4, 2026",
            "pm 3:30",
            "3:30 pm",
            "1.234,56",
            "1,5",
        ] {
            assert_eq!(pin("en-US", s), p(s), "{s}");
        }
        assert_eq!(p("25/09/2026").value, Value::text("25/09/2026"));
        assert_eq!(p("3$").value, Value::text("3$"));
        assert_eq!(p("pm 3:30").value, Value::text("pm 3:30"));
        assert_eq!(p("Mar. 4, 2026").value, Value::text("Mar. 4, 2026"));
    }

    #[test]
    /// Interpret decimal and grouping separators according to each decimal-comma region.
    fn decimal_comma_regions_read_their_numbers() {
        let n = pin("pt-BR", "1.234,56");
        assert_eq!(n.value, Value::Number(1234.56));
        assert_eq!(n.format, Some("#,##0.00"));
        assert_eq!(pin("pt-BR", "1.234").value, Value::Number(1234.0));
        assert_eq!(pin("pt-BR", "3,5").value, Value::Number(3.5));
        assert_eq!(pin("pt-BR", "3,5").format, None);
        assert_eq!(pin("pt-BR", "12,5%").value, Value::Number(0.125));
        assert_eq!(pin("pt-BR", "-0,5").value, Value::Number(-0.5));
        assert_eq!(pin("pt-BR", "1,5e3").value, Value::Number(1500.0));
        assert_eq!(pin("de-DE", "1,234.5").value, Value::text("1,234.5"));
        assert_eq!(pin("pt-BR", "1,23,4").value, Value::text("1,23,4"));
        assert_eq!(pin("de-DE", "12.34").value.as_f64().map(|_| ()), None, "a point is not a decimal in de-DE");
        // "1.5" is 1 May there, as in Excel, not a number.
        assert_eq!(pin("fr-FR", "1.5").format, Some("d-mmm"));
    }

    #[test]
    /// Apply regional grouping to the whole-number part of mixed fractions.
    fn mixed_fractions_read_their_whole_part_in_the_region() {
        assert_eq!(pin("de-DE", "1.000 1/2").value, Value::Number(1000.5));
        assert_eq!(pin("de-DE", "1,5 1/2").value, Value::Number(2.0));
        assert_eq!(pin("de-DE", "-2 1/4").value, Value::Number(-2.25));
        assert_eq!(pin("ru-RU", "1\u{a0}000 1/2").value, Value::Number(1000.5));
        assert_eq!(pin("en-US", "1 1/2").value, Value::Number(1.5));
        assert_eq!(pin("de-DE", "1.5 1/2").value, Value::text("1.5 1/2"));
    }

    #[test]
    /// Accept interchangeable Unicode spacing characters in space-grouping regions.
    fn group_separators_that_are_spaces() {
        assert_eq!(pin("ru-RU", "1\u{a0}234,5").value, Value::Number(1234.5));
        assert_eq!(pin("ru-RU", "1 234,5").value, Value::Number(1234.5));
        assert_eq!(pin("fr-FR", "1\u{202f}234").value, Value::Number(1234.0));
        assert_eq!(pin("cs-CZ", "12\u{a0}345,67").format, Some("#,##0.00"));
        assert_eq!(pin("ru-RU", "hello world").value, Value::text("hello world"));
        assert_eq!(pin("fr-FR", "1 234 5").value, Value::text("1 234 5"));
    }

    /// The updated Region dependency reaches the parser, including both Swiss apostrophes.
    #[test]
    fn updated_swiss_regions_parse_grouping_and_dates() {
        for tag in ["en-CH", "de-CH", "fr-CH", "it-CH"] {
            for input in ["1'234.50", "1’234.50"] {
                assert_eq!(pin(tag, input).value, Value::Number(1234.5), "{tag}: {input}");
            }
            assert_eq!(pin(tag, "31.12.2026").value, pin("en-US", "2026-12-31").value, "{tag}");
        }
        for (tag, expected) in [("fr-LI", "fr-CH"), ("it-LI", "it-CH")] {
            assert_eq!(crate::region::lookup(tag).tag, expected);
            let parsed = parse_input_in("1’234.50", DateSystem::D1900, crate::region::lookup(tag));
            assert_eq!(parsed.value, Value::Number(1234.5), "{tag}");
        }
        assert_eq!(pin("nl-NL", "1.234,50").value, Value::Number(1234.5));
    }

    #[test]
    /// Read Indian digit grouping without changing the represented number.
    fn indian_grouping() {
        assert_eq!(pin("en-IN", "12,34,567.89").value, Value::Number(1234567.89));
        assert_eq!(pin("en-IN", "1,234,567.89").value, Value::Number(1234567.89));
        assert_eq!(pin("en-IN", "12,34,56").value, Value::text("12,34,56"));
        assert_eq!(pin("en-IN", "₹1,00,000").value, Value::Number(100000.0));
        assert_eq!(pin("en-IN", "₹1,00,000").format, Some("\"₹\"#,##0"));
    }

    #[test]
    /// Accept regional currency symbols while retaining canonical currency format codes.
    fn currency_follows_the_region() {
        let a = pin("pt-BR", "R$ 3,50");
        assert_eq!((a.value, a.format), (Value::Number(3.5), Some("\"R$\" #,##0.00")));
        let b = pin("de-DE", "1.234,50 €");
        assert_eq!((b.value, b.format), (Value::Number(1234.5), Some("#,##0.00 \"€\"")));
        assert_eq!(pin("de-DE", "3 €").format, Some("#,##0 \"€\""));
        assert_eq!(pin("de-DE", "-3 €").value, Value::Number(-3.0));
        assert_eq!(pin("pt-BR", "$3").value, Value::text("$3"));
        assert_eq!(pin("en-GB", "£1,200.50").value, Value::Number(1200.5));
        assert_eq!(pin("cs-CZ", "99\u{a0}Kč").value, Value::Number(99.0));
        assert_eq!(pin("ja-JP", "¥1,000").value, Value::Number(1000.0));
    }

    #[test]
    /// Distinguish MDY, DMY and YMD dates, including two-digit and explicit four-digit years.
    fn dates_in_the_regions_order() {
        let d = |r: &str, s: &str| pin(r, s).value;
        assert_eq!(d("en-GB", "25/09/2026"), Value::Number(46290.0));
        assert_eq!(d("en-US", "9/25/2026"), Value::Number(46290.0));
        assert_eq!(d("de-DE", "25.09.2026"), Value::Number(46290.0));
        assert_eq!(d("pt-BR", "25/09/2026"), Value::Number(46290.0));
        assert_eq!(d("ru-RU", "25.09.2026"), Value::Number(46290.0));
        assert_eq!(d("cs-CZ", "25. 9. 2026"), Value::Number(46290.0));
        assert_eq!(d("ja-JP", "2026/9/25"), Value::Number(46290.0));
        assert_eq!(d("ko-KR", "2026-09-25"), Value::Number(46290.0));
        assert_eq!(d("zh-TW", "2026/09/25"), Value::Number(46290.0));
        assert_eq!(d("en-IN", "25/09/2026"), Value::Number(46290.0));
        // Day first: 9/25 isn't a date, and 12/1/2026 is 12 January.
        assert_eq!(d("en-GB", "09/25/2026"), Value::text("09/25/2026"));
        assert_eq!(d("en-GB", "12/1/2026"), Value::Number(46034.0));
        assert_eq!(d("en-US", "12/1/2026"), Value::Number(46357.0));
        // Two-digit years, ISO, impossible dates.
        assert_eq!(d("en-GB", "25/09/26"), Value::Number(46290.0));
        assert_eq!(d("en-GB", "2026-09-25"), Value::Number(46290.0));
        assert_eq!(d("de-DE", "31.04.2026"), Value::text("31.04.2026"));
        // The format is the system short date (built-in 14), displayed per region.
        assert_eq!(pin("en-GB", "25/09/2026").format, Some("m/d/yyyy"));
        assert_eq!(pin("ja-JP", "2026/9/25").format, Some("m/d/yyyy"));
        assert_eq!(pin("en-GB", "2026-09-25").format, Some("yyyy-mm-dd"));
        // Day and month of the current year, month and year.
        assert_eq!(pin("de-DE", "25.9").format, Some("d-mmm"));
        assert_eq!(pin("en-GB", "9/2026").format, Some("mmm-yy"));
        assert_eq!(pin("en-GB", "9/2026").value, Value::Number(46266.0));
        assert_eq!(pin("ja-JP", "2026/9").value, Value::Number(46266.0));
    }

    #[test]
    /// Recognize localized month names and connectors in date text.
    fn month_names_in_local_words() {
        let d = |r: &str, s: &str| pin(r, s).value;
        assert_eq!(d("de-DE", "25. September 2026"), Value::Number(46290.0));
        assert_eq!(d("de-DE", "25-Sep-2026"), Value::Number(46290.0));
        assert_eq!(d("fr-FR", "25 septembre 2026"), Value::Number(46290.0));
        assert_eq!(d("fr-FR", "25 SEPT. 2026"), Value::Number(46290.0));
        assert_eq!(d("es-ES", "25 de septiembre de 2026"), Value::Number(46290.0));
        assert_eq!(d("pt-BR", "25 de setembro de 2026"), Value::Number(46290.0));
        assert_eq!(d("it-IT", "25 Settembre 2026"), Value::Number(46290.0));
        assert_eq!(d("ru-RU", "25 сентября 2026"), Value::Number(46290.0));
        assert_eq!(d("ru-RU", "25 сентября 2026 г."), Value::Number(46290.0));
        assert_eq!(d("cs-CZ", "25. září 2026"), Value::Number(46290.0));
        assert_eq!(d("en-GB", "25 Sept 2026"), Value::Number(46290.0));
        assert_eq!(d("en-GB", "Sep 25, 2026"), Value::Number(46290.0));
        assert_eq!(d("de-DE", "25. Sepxx 2026"), Value::text("25. Sepxx 2026"));
        assert_eq!(pin("de-DE", "25-Sep-2026").format, Some("d-mmm-yy"));
    }

    #[test]
    /// Read regional time separators and localized AM/PM markers.
    fn times_in_the_regions_words() {
        let d = |r: &str, s: &str| pin(r, s).value;
        assert_eq!(d("de-DE", "15:30"), Value::Number(15.5 / 24.0));
        assert_eq!(d("de-DE", "3:30 PM"), Value::Number(15.5 / 24.0));
        assert_eq!(d("ja-JP", "午後3:30"), Value::Number(15.5 / 24.0));
        assert_eq!(d("ja-JP", "午後 3:30"), Value::Number(15.5 / 24.0));
        assert_eq!(d("ko-KR", "오후 3:30"), Value::Number(15.5 / 24.0));
        assert_eq!(d("zh-CN", "上午12:00"), Value::Number(0.0));
        assert_eq!(d("es-ES", "3:30 p. m."), Value::Number(15.5 / 24.0));
        assert_eq!(d("cs-CZ", "3:30 odp."), Value::Number(15.5 / 24.0));
        assert_eq!(pin("de-DE", "10:30:15,5").value, Value::Number(time_fraction(10.0, 30.0, 15.5)));
        assert_eq!(d("de-DE", "25.09.2026 15:30"), Value::Number(46290.0 + 15.5 / 24.0));
        assert_eq!(d("ja-JP", "2026/9/25 午後3:30"), Value::Number(46290.0 + 15.5 / 24.0));
        assert_eq!(pin("de-DE", "25.09.2026 15:30").format, Some("m/d/yyyy h:mm"));
        assert_eq!(pin("ja-JP", "午後3:30").format, Some("h:mm AM/PM"));
    }

    #[test]
    /// Keep malformed, oversized and non-finite input bounded and non-panicking in every registry region.
    fn hostile_input_never_panics_in_any_region() {
        let nasty = [
            "",
            " ",
            "-",
            "()",
            "(",
            "€",
            "R$",
            "%",
            "1,",
            ",1",
            "1,,2",
            ".",
            "..",
            "////",
            "a/b/c",
            "2026//",
            "9999999999999999999/1/1",
            "1e999",
            "\u{0}",
            "٣٫٥",
            "1\u{a0}",
            "午後",
            "午後:",
            "::",
            ":",
            "p",
            "a",
            "de de de",
            "г.",
            "25. 25. 25.",
            "1.2.3.4.5",
            "🙂/🙂/🙂",
            "-€",
            "€-",
            "1 e 3",
        ];
        for r in crate::region::all() {
            for s in nasty {
                let _ = parse_input_in(s, DateSystem::D1900, r);
                let _ = parse_input_in(s, DateSystem::D1904, r);
            }
        }
    }

    #[test]
    fn numbers_stored_as_text() {
        for (text, n) in [
            ("123", 123.0),
            (" 42 ", 42.0),
            ("-1,000.5", -1000.5),
            ("$3", 3.0),
            ("50%", 0.5),
            ("1E3", 1000.0),
            ("(100)", -100.0),
            ("$(5)", -5.0),
            ("(5)%", -0.05),
        ] {
            assert_eq!(number_stored_as_text(text), Some(n), "{text}");
        }
        // Dates, times, fractions, words and blanks are not flagged.
        for text in ["3/4/2026", "10:30", "1 1/2", "abc", "12abc", "", "  ", "TRUE", "#N/A", "((1))", "(-5)", "$(5)%", "(1/2)"] {
            assert_eq!(number_stored_as_text(text), None, "{text}");
        }
    }
}
