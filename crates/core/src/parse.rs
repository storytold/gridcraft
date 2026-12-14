//! Parsing what people type into a cell (and numeric text in formulas).
//!
//! Recognises numbers with thousands separators, percentages, currency, scientific notation,
//! fractions (`1 1/2`), dates (`3/4/2026`, `2026-03-04`, `4-Mar-2026`, `Mar 4, 2026`), times
//! (`10:30`, `10:30:15 PM`) and date-times. The default region is English (United States);
//! [`parse_input_in`] reads the decimal and thousands separators of any [`Region`].

use crate::date::{DateSystem, serial_from_ymd, time_fraction};
use crate::region::{DateOrder, EN_US, Grouping, Region};
use crate::value::{CellError, Value};

/// A parsed entry: its value and the number format Excel would apply automatically.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub value: Value,
    pub format: Option<&'static str>,
}

/// Interprets typed cell input (not formulas). Text that isn't a number, date, boolean or error
/// stays text. A leading apostrophe forces text. Numbers are read with en-US separators.
pub fn parse_input(s: &str, sys: DateSystem) -> Parsed {
    parse_input_in(s, sys, &EN_US)
}

/// Like [`parse_input`], reading numbers, dates and times in `region`
/// (`1.769,41` is a number in `pt-BR`). Fractions keep their en-US spelling.
pub fn parse_input_in(s: &str, sys: DateSystem, region: &Region) -> Parsed {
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
    if let Some((n, f)) = parse_numeric(t, sys, region) {
        return Parsed { value: Value::number(n), format: f };
    }
    Parsed { value: Value::text(s), format: None }
}

/// Numeric text as arithmetic coerces it ("1,000", "50%", "$3", "1/2/2020", "10:00").
pub fn parse_number_text(s: &str) -> Option<f64> {
    parse_number_text_in_region(s, DateSystem::D1900, &EN_US)
}

/// Like [`parse_number_text`], with date text read in the given workbook date system.
pub fn parse_number_text_in(s: &str, sys: DateSystem) -> Option<f64> {
    parse_number_text_in_region(s, sys, &EN_US)
}

/// Like [`parse_number_text_in`], reading numbers with the decimal and thousands separators of
/// `region`: `">1.200,00"` is 1200 in `pt-BR`, where [`parse_number_text_in`] finds no number.
pub fn parse_number_text_in_region(s: &str, sys: DateSystem, region: &Region) -> Option<f64> {
    parse_numeric(s.trim(), sys, region).map(|(n, _)| n)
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
            && parse_number_text_in_region(input, DateSystem::D1900, &EN_US).is_none()
            && !input
                .strip_prefix('+')
                .is_some_and(|time| time.contains(':') && parse_number_text_in_region(time, DateSystem::D1900, &EN_US).is_some()))
}

/// A number in a command's text parameter or criterion. The en-US number the API sends is read
/// first (`12.5`, which `pt-BR` would read as a date, 12 May; `1,234`, as a custom filter operand
/// is read), then the region's typed form (`12,5`, `R$ 10` in `pt-BR`), then the en-US typed forms.
pub fn parse_number_param(s: &str, sys: DateSystem, region: &Region) -> Option<f64> {
    let t = s.trim();
    if let Some((n, _)) = parse_plain(t, &EN_US) {
        return Some(n);
    }
    parse_number_text_in_region(t, sys, region).or_else(|| parse_number_text_in_region(t, sys, &EN_US))
}

/// Text that Excel's "Number Stored as Text" check flags: it would be a number if typed (signs,
/// thousands separators, currency, percent, exponent, a parenthesised negative). Dates, times and
/// fractions kept as text are not flagged, as in Excel.
pub fn number_stored_as_text(s: &str) -> Option<f64> {
    number_stored_as_text_in(s, &EN_US)
}

/// Like [`number_stored_as_text`], with numbers read in the given region.
pub fn number_stored_as_text_in(s: &str, region: &Region) -> Option<f64> {
    let t = s.trim();
    // The same parentheses typed entry reads, accounting forms included: `$(5)`, `(5)%`.
    match parenthesized(t, region) {
        Some(inner) if after_leading_currency(&inner, region).starts_with(['-', '+', '(']) => None,
        Some(inner) => parse_plain(&inner, region).map(|(n, _)| -n),
        None => parse_plain(t, region).map(|(n, _)| n),
    }
}

fn parse_numeric(t: &str, sys: DateSystem, region: &Region) -> Option<(f64, Option<&'static str>)> {
    // Parenthesised negatives: (100) = -100, and the accounting forms `$(100)` and `(5)%`.
    if let Some(inner) = parenthesized(t, region) {
        // Excel reads no sign and no nested parentheses inside: `(-5)`, `($-5)`, `((5))`.
        if after_leading_currency(&inner, region).starts_with(['-', '+', '(']) {
            return None;
        }
        let r = parse_plain(&inner, region).or_else(|| parse_fraction(&inner).map(|n| (n, Some("# ?/?"))));
        return r.map(|(n, f)| (-n, f));
    }
    parse_unparenthesised(t, sys, region)
}

fn parse_unparenthesised(t: &str, sys: DateSystem, region: &Region) -> Option<(f64, Option<&'static str>)> {
    if t.is_empty() {
        return None;
    }
    if let Some(r) = parse_plain(t, region) {
        return Some(r);
    }
    if let Some(r) = parse_fraction(t) {
        return Some((r, Some("# ?/?")));
    }
    if let Some(r) = parse_datetime(t, sys, region) {
        return Some(r);
    }
    None
}

/// The number inside accounting parentheses, as plain text: `(5)` gives `5`. A leading currency
/// symbol may stand before them (`$(5)` reads as `($5)`, `R$ (5)` as `(R$ 5)` in `pt-BR`) and a
/// percent sign after them (`(5)%` reads as `(5%)`), with spaces around either. The caller reads
/// only a plain number or a fraction from it.
fn parenthesized(t: &str, region: &Region) -> Option<String> {
    let (currency, rest) = leading_currency(t, region).unwrap_or(("", t));
    let rest = rest.strip_prefix('(')?;
    let (body, percent) = match rest.strip_suffix(')') {
        Some(b) => (b, ""),
        None => (rest.strip_suffix('%')?.trim_end().strip_suffix(')')?, "%"),
    };
    Some(format!("{currency}{}{percent}", body.trim()))
}

/// The number text with the region's decimal point as `.` and its grouping characters as `,`, so
/// the en-US rules below read any region. Reject foreign separators before they can be misread.
fn canonical_separators<'a>(s: &'a str, region: &Region) -> Option<std::borrow::Cow<'a, str>> {
    if region.decimal == '.' && region.group == ',' {
        return Some(std::borrow::Cow::Borrowed(s));
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == region.decimal {
            out.push('.');
        } else if region.is_group(c) {
            out.push(',');
        } else if matches!(c, '.' | ',') {
            return None;
        } else {
            out.push(c);
        }
    }
    Some(std::borrow::Cow::Owned(out))
}

/// The currency formats of an amount typed with the en-US `$`, which every region reads.
const DOLLAR_FORMATS: (&str, &str) = ("\"$\"#,##0.00", "\"$\"#,##0");

/// The currency symbol at the start of `s` and the text after it, trimmed: the region's own
/// symbol where it comes before the number (`R$ 10` in `pt-BR`), or the `$` every region reads.
fn leading_currency<'a>(s: &'a str, region: &Region) -> Option<(&'static str, &'a str)> {
    if region.currency_first()
        && !region.currency.is_empty()
        && let Some(r) = s.strip_prefix(region.currency)
    {
        return Some((region.currency, r.trim_start()));
    }
    s.strip_prefix('$').map(|r| ("$", r.trim_start()))
}

/// `s` without a leading currency symbol.
fn after_leading_currency<'a>(s: &'a str, region: &Region) -> &'a str {
    leading_currency(s, region).map_or(s, |(_, r)| r)
}

/// `s` without the region's currency symbol where it comes after the number (`10 €` in
/// `de-DE`), trimmed.
fn before_trailing_currency<'a>(s: &'a str, region: &Region) -> Option<&'a str> {
    if region.currency_first() || region.currency.is_empty() {
        return None;
    }
    s.strip_suffix(region.currency).map(str::trim_end)
}

/// The formats (with decimals, whole) an amount typed with `symbol` gets.
fn currency_formats(symbol: &str, region: &Region) -> (&'static str, &'static str) {
    if symbol == region.currency { (region.currency_format, region.currency_format_int) } else { DOLLAR_FORMATS }
}

/// Signs, currency, thousands separators, percent, exponent. The separators and the currency are
/// `region`'s: `1.769,41` reads in `pt-BR` and `1,769.41` in `en-US`, `R$ 10` in `pt-BR` and `$10`
/// everywhere. The format returned is canonical.
fn parse_plain(t: &str, region: &Region) -> Option<(f64, Option<&'static str>)> {
    let mut s = t;
    let mut neg = false;
    let mut currency: Option<(&'static str, &'static str)> = None;
    let mut percent = false;
    if let Some(r) = s.strip_prefix('-') {
        neg = true;
        s = r.trim_start();
    } else if let Some(r) = s.strip_prefix('+') {
        s = r.trim_start();
    }
    if let Some((symbol, r)) = leading_currency(s, region) {
        currency = Some(currency_formats(symbol, region));
        s = r;
        if !neg && let Some(r2) = s.strip_prefix('-') {
            neg = true;
            s = r2;
        }
    } else if let Some(r) = before_trailing_currency(s, region) {
        currency = Some((region.currency_format, region.currency_format_int));
        s = r;
    }
    if let Some(r) = s.strip_suffix('%') {
        percent = true;
        s = r.trim_end();
    }
    // Excel reads `$5` and `5%` but not `$5%`.
    if s.is_empty() || currency.is_some() && percent {
        return None;
    }
    let s = canonical_separators(s, region)?;
    let s = s.as_ref();
    let has_sep = s.contains(',');
    let digits: String = if has_sep {
        // Thousands separators must be in groups of three before the decimal point, or in the
        // Indian system a last group of three after groups of two (`12,34,567`).
        let (int, tail) = s.split_at(s.find(['.', 'e', 'E']).unwrap_or(s.len()));
        if !int.bytes().all(|b| b == b',' || b.is_ascii_digit()) {
            return None;
        }
        let groups: Vec<&str> = int.split(',').collect();
        let (first, rest) = groups.split_first()?;
        let grouped = match region.grouping {
            Grouping::Thousands => first.len() <= 3 && rest.iter().all(|g| g.len() == 3),
            Grouping::Indian => {
                let (last, middle) = rest.split_last()?;
                first.len() <= 2 && last.len() == 3 && middle.iter().all(|g| g.len() == 2)
            }
        };
        if first.is_empty() || !grouped {
            return None;
        }
        let mut d = groups.concat();
        d.push_str(tail);
        d
    } else {
        s.to_string()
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
    let fmt = if let Some((decimals, whole)) = currency {
        Some(if digits.contains('.') { decimals } else { whole })
    } else if percent {
        Some(if digits.contains('.') { "0.00%" } else { "0%" })
    } else if sci {
        Some("0.00E+00")
    } else if has_sep {
        Some(if digits.contains('.') { "#,##0.00" } else { "#,##0" })
    } else {
        None
    };
    Some((n, fmt))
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
fn parse_fraction(t: &str) -> Option<f64> {
    let (whole, frac) = t.split_once(' ')?;
    let neg = whole.starts_with('-');
    let w = plain_number(whole.trim_start_matches('-'), false)?;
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

/// Month number for a month name in `region`, or in English, which every region reads.
fn month_from_name(s: &str, region: &Region) -> Option<u32> {
    region.month_from_name(s).or_else(|| EN_US.month_from_name(s))
}

/// Time part: `h:mm`, `h:mm:ss`, `h:mm:ss.000`, `h AM`, with optional AM/PM: the region's markers
/// (`p. m.` in `es-ES`) or the English `am`/`pm`/`a`/`p`.
fn parse_time(t: &str, region: &Region) -> Option<(f64, bool, bool)> {
    let t = t.trim();
    let lower = t.to_lowercase();
    let [am, pm] = region.am_pm.map(str::to_lowercase);
    let cut = |local: &str, en: &str, short: char| {
        Some(local)
            .filter(|m| !m.is_empty())
            .and_then(|m| lower.strip_suffix(m))
            .or_else(|| (!local.is_ascii()).then(|| lower.strip_prefix(local)).flatten())
            .or_else(|| lower.strip_suffix(en))
            .or_else(|| lower.strip_suffix(short))
            .map(|b| b.trim().to_string())
    };
    let (body, ampm) = if let Some(b) = cut(&am, "am", 'a') {
        (b, Some(false))
    } else if let Some(b) = cut(&pm, "pm", 'p') {
        (b, Some(true))
    } else {
        (lower.clone(), None)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() == 1 && ampm.is_none() {
        return None;
    }
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.starts_with('+')) {
        return None;
    }
    let mut h = plain_number(parts.first()?, false)?;
    let m = parts.get(1).map_or(Some(0.0), |p| plain_number(p, false))?;
    let s = parts.get(2).map_or(Some(0.0), |p| {
        if region.decimal != '.' && p.contains(region.decimal) { plain_number(&p.replace(region.decimal, "."), true) } else { plain_number(p, true) }
    })?;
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

fn parse_date(t: &str, sys: DateSystem, region: &Region) -> Option<(f64, &'static str)> {
    let t = t.trim().trim_end_matches(',');
    let num = |s: &str| {
        let s = s.trim();
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok()
    };
    // Expand only abbreviated years. An explicit four-digit year keeps its century.
    let year = |s: &str| {
        let y = num(s)?;
        Some(if s.len() > 2 {
            y
        } else if y < 30 {
            2000 + y
        } else {
            1900 + y
        })
    };
    let month_day = |first, second| match region.date_order {
        DateOrder::Dmy => (second, first),
        DateOrder::Mdy | DateOrder::Ymd => (first, second),
    };
    // Keep a month's abbreviation period when another separator follows it
    // (4-janv.-26) or it ends the date (4-janv.). A numeric dot still separates fields.
    let seps: &[char] = &['/', '-', '.'];
    let mut parts = Vec::new();
    let mut start = 0;
    for (at, separator) in t.match_indices(seps) {
        let next = at + separator.len();
        if separator == "." && (next == t.len() || t.get(next..)?.starts_with(seps)) && t.get(start..at)?.ends_with(char::is_alphabetic) {
            continue;
        }
        parts.push(t.get(start..at)?);
        start = next;
    }
    parts.push(t.get(start..)?);
    if parts.len() == 3 {
        let (a, b, c) = (parts[0].trim(), parts[1].trim(), parts[2].trim());
        if (a.len() == 4 || region.date_order == DateOrder::Ymd)
            && let (Some(y), Some(m), Some(d)) = (year(a), num(b), num(c))
        {
            let format = if a.len() == 4 && (region.date_order != DateOrder::Ymd || t.contains('-')) { "yyyy-mm-dd" } else { region.short_date };
            return valid_ymd(sys, y, m, d).map(|s| (s, format));
        }
        if let (Some(m), Some(d), Some(y)) = (num(a), num(b), year(c)) {
            let (m, d) = month_day(m, d);
            return valid_ymd(sys, y, m, d).map(|s| (s, region.short_date));
        }
        // 4-Mar-2026
        if let (Some(d), Some(m), Some(y)) = (num(a), month_from_name(b, region), year(c)) {
            return valid_ymd(sys, y, m as i64, d).map(|s| (s, "d-mmm-yy"));
        }
    }
    if parts.len() == 2 {
        let (a, b) = (parts[0].trim(), parts[1].trim());
        // Resolve explicit month/year pairs before falling back to the current year.
        if let (Some(m), Some(d)) = (num(a), num(b)) {
            if a.len() == 4 && region.date_order == DateOrder::Ymd {
                return valid_ymd(sys, m, d, 1).map(|s| (s, "mmm-yy"));
            }
            if b.len() == 4 {
                return valid_ymd(sys, d, m, 1).map(|s| (s, "mmm-yy"));
            }
            let (m, d) = month_day(m, d);
            let y = current_year();
            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                return valid_ymd(sys, y, m, d).map(|s| (s, "d-mmm"));
            }
        }
        if let (Some(d), Some(m)) = (num(a), month_from_name(b, region)) {
            return valid_ymd(sys, current_year(), m as i64, d).map(|s| (s, "d-mmm"));
        }
        if let (Some(m), Some(y)) = (month_from_name(a, region), year(b)) {
            return valid_ymd(sys, y, m as i64, 1).map(|s| (s, "mmm-yy"));
        }
    }
    // Long dates allow local connectors between fields and a Russian year suffix.
    let mut words = t.split([' ', ',']).filter(|w| !w.is_empty());
    let connector = |w: &str| matches!(region.tag, "es-ES" | "pt-BR" | "pt-PT") && (w.eq_ignore_ascii_case("de") || w.eq_ignore_ascii_case("del"));
    let first = words.next()?;
    let mut next_field = || words.next().and_then(|w| if connector(w) { words.next() } else { Some(w) });
    let second = next_field()?;
    let last = next_field()?;
    if let Some(suffix) = words.next()
        && (region.tag != "ru-RU" || !matches!(suffix, "г" | "г." | "Г" | "Г.") || words.next().is_some())
    {
        return None;
    }
    let (m, day) = if let Some(m) = month_from_name(first, region) { (m, second) } else { (month_from_name(second, region)?, first) };
    let (day, last) =
        if region.date_sep == '.' { (day.strip_suffix('.').unwrap_or(day), last.strip_suffix('.').unwrap_or(last)) } else { (day, last) };
    valid_ymd(sys, year(last)?, i64::from(m), num(day)?).map(|s| (s, "d-mmm-yy"))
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

fn parse_datetime(t: &str, sys: DateSystem, region: &Region) -> Option<(f64, Option<&'static str>)> {
    if let Some((tf, secs, ampm)) = parse_time(t, region) {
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
    if let Some((d, f)) = parse_date(t, sys, region) {
        return Some((d, Some(f)));
    }
    // date + time: split at the last space(s) before a time-looking tail. Only splits where the
    // tail could be a time are tried: a long tail can't parse, so this stays linear in the text
    // instead of reparsing every prefix for every space (one long text field quadratic).
    for (i, _) in t.match_indices(' ') {
        let Some(b) = t.get(i + 1..) else { continue };
        // Local AM/PM markers may precede the hour.
        if b.len() > 36 || !b.contains(':') {
            continue;
        }
        if let (Some((d, _)), Some((tf, _, _))) = (t.get(..i).and_then(|a| parse_date(a, sys, region)), parse_time(b, region)) {
            return Some((d + tf, Some(region.datetime)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // The en-US entry points, called through their region forms with en-US explicit.
    fn parse_input(s: &str, sys: DateSystem) -> Parsed {
        parse_input_in(s, sys, &EN_US)
    }

    fn parse_number_text(s: &str) -> Option<f64> {
        parse_number_text_in_region(s, DateSystem::D1900, &EN_US)
    }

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

    /// B6: an amount typed with the region's currency symbol, before or after the number as the
    /// region writes it, is a number with the region's currency format. `$` still reads.
    #[test]
    fn typed_currency_reads_in_the_region() {
        let br = crate::region::lookup("pt-BR");
        let de = crate::region::lookup("de-DE");
        let typed = |s: &str, r: &Region| parse_input_in(s, DateSystem::D1900, r);
        let num = |n: f64, f: &'static str| Parsed { value: Value::number(n), format: Some(f) };
        assert_eq!(typed("R$ 10", br), num(10.0, "\"R$\" #,##0"));
        assert_eq!(typed("R$10,50", br), num(10.5, "\"R$\" #,##0.00"));
        assert_eq!(typed("-R$ 1.200,00", br), num(-1200.0, "\"R$\" #,##0.00"));
        assert_eq!(typed("(R$ 5)", br), num(-5.0, "\"R$\" #,##0"));
        assert_eq!(typed("10 €", de), num(10.0, "#,##0 \"€\""));
        assert_eq!(typed("1.234,5€", de), num(1234.5, "#,##0.00 \"€\""));
        assert_eq!(typed("$5", br), num(5.0, "\"$\"#,##0"));
        assert_eq!(typed("R$ 5%", br).value, Value::text("R$ 5%"));
        assert_eq!(parse_number_text_in_region("R$ 1.200,00", DateSystem::D1900, br), Some(1200.0));
        // en-US: unchanged.
        assert_eq!(p("$1,200.50"), num(1200.5, "\"$\"#,##0.00"));
        assert_eq!(p("R$ 10").value, Value::text("R$ 10"));
        assert_eq!(p("10 €").value, Value::text("10 €"));
    }
}
