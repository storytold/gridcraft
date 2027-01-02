//! Column types: detecting them (Data Type Detection, "based on first 200 rows") and converting
//! values (Change Type, optionally Using Locale).

use gridcraft_core::date::serial_from_ymd;
use gridcraft_core::region::{DateOrder, EN_US, Grouping};
use gridcraft_core::{CellError, DateSystem, Region, Value};
use gridcraft_model::query::ColType;

/// Rows looked at to detect a column's type.
pub const DETECT_ROWS: usize = 200;

/// The type a column's values suggest: the first [`DETECT_ROWS`] non-null values decide.
pub fn detect<'a>(values: impl Iterator<Item = &'a Value>, region: &Region, sys: DateSystem) -> ColType {
    let mut seen = 0usize;
    // Candidates still possible, most specific first.
    let (mut whole, mut number, mut logical, mut date, mut datetime, mut time) = (true, true, true, true, true, true);
    let mut texts = 0usize;
    for v in values {
        if seen >= DETECT_ROWS {
            break;
        }
        match v {
            Value::Empty => continue,
            Value::Text(t) if t.trim().is_empty() => continue,
            Value::Number(n) => {
                whole &= n.fract() == 0.0 && n.abs() < 9.0e15;
                logical = false;
                date = false;
                datetime = false;
                time = false;
            }
            Value::Bool(_) => {
                whole = false;
                number = false;
                date = false;
                datetime = false;
                time = false;
            }
            Value::Text(t) => {
                texts += 1;
                let t = t.trim();
                // A code (`03001`, a 20-digit account) would lose digits as a number.
                let digits = t.bytes().filter(u8::is_ascii_digit).count();
                let code = digits > 15 || (t.starts_with('0') && t.len() > 1 && digits == t.len());
                let n = parse_number(t, region).filter(|_| !code);
                whole &= n.is_some_and(|n| n.fract() == 0.0 && n.abs() < 9.0e15) && !t.contains(['%', 'e', 'E']);
                number &= n.is_some();
                logical &= t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false");
                let d = parse_datetime(t, region, sys);
                date &= d.is_some_and(|(_, has_time)| !has_time);
                datetime &= d.is_some_and(|(_, has_time)| has_time);
                time &= parse_time(t).is_some();
            }
            // It stays an error in any type, and says nothing of the rest: one `#N/A` doesn't make
            // texts of a column's numbers.
            Value::Error(_) => continue,
            Value::Array(_) => {
                whole = false;
                number = false;
                logical = false;
                date = false;
                datetime = false;
                time = false;
            }
        }
        seen += 1;
    }
    if seen == 0 {
        return if texts == 0 { ColType::Any } else { ColType::Text };
    }
    if whole && number {
        ColType::Whole
    } else if number {
        ColType::Number
    } else if logical {
        ColType::Logical
    } else if date {
        ColType::Date
    } else if datetime {
        ColType::DateTime
    } else if time {
        ColType::Time
    } else if texts > 0 {
        ColType::Text
    } else {
        ColType::Any
    }
}

/// A value converted to `to`. Null stays null and errors stay errors; a value that can't be
/// converted becomes an error value (`#VALUE!`), as Power Query shows `Error` in the cell.
pub fn convert(v: &Value, to: ColType, region: &Region, sys: DateSystem) -> Value {
    let fail = Value::Error(CellError::Value);
    match v {
        Value::Empty | Value::Error(_) => return v.clone(),
        Value::Array(_) => return fail,
        Value::Text(t) if t.is_empty() && to != ColType::Text && to != ColType::Any => return Value::Empty,
        _ => {}
    }
    match to {
        ColType::Any => v.clone(),
        ColType::Text => match v {
            Value::Text(_) => v.clone(),
            Value::Bool(b) => Value::text(if *b { "true" } else { "false" }),
            Value::Number(n) => Value::text(gridcraft_core::number_to_text(*n)),
            _ => fail,
        },
        ColType::Number | ColType::Currency | ColType::Whole | ColType::Percentage => {
            let n = match v {
                Value::Number(n) => Some(*n),
                Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
                Value::Text(t) => parse_number(t.trim(), region).or_else(|| parse_datetime(t.trim(), region, sys).map(|(n, _)| n)),
                _ => None,
            };
            match n.filter(|n| n.is_finite()) {
                Some(n) => Value::number(match to {
                    // Int64: to the nearest whole number, halves to even (Number.Round's default).
                    ColType::Whole => round_half_even(n),
                    ColType::Currency => (n * 10_000.0).round() / 10_000.0,
                    _ => n,
                }),
                None => fail,
            }
        }
        ColType::Logical => match v {
            Value::Bool(_) => v.clone(),
            Value::Number(n) => Value::Bool(*n != 0.0),
            Value::Text(t) if t.trim().eq_ignore_ascii_case("true") => Value::Bool(true),
            Value::Text(t) if t.trim().eq_ignore_ascii_case("false") => Value::Bool(false),
            _ => fail,
        },
        ColType::Date | ColType::DateTime | ColType::Time => {
            let n = match v {
                Value::Number(n) => Some(*n),
                Value::Text(t) => {
                    let t = t.trim();
                    if to == ColType::Time {
                        parse_time(t).or_else(|| parse_datetime(t, region, sys).map(|(n, _)| n.fract()))
                    } else {
                        parse_datetime(t, region, sys).map(|(n, _)| n)
                    }
                }
                _ => None,
            };
            match n.filter(|n| n.is_finite() && *n >= 0.0) {
                Some(n) => Value::number(match to {
                    ColType::Date => n.floor(),
                    ColType::Time => n.fract(),
                    _ => n,
                }),
                None => fail,
            }
        }
    }
}

fn round_half_even(n: f64) -> f64 {
    let r = n.round();
    if (n - n.trunc()).abs() == 0.5 && r % 2.0 != 0.0 { r - n.signum() } else { r }
}

/// A number written in `region`'s conventions: sign, group separators, decimal separator, a
/// currency symbol, a percent sign, parentheses for negatives, exponents.
pub fn parse_number(t: &str, region: &Region) -> Option<f64> {
    let mut s = t.trim().to_string();
    if s.is_empty() || s.len() > 400 {
        return None;
    }
    let mut neg = false;
    if let Some(inner) = s.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        neg = true;
        s = inner.to_string();
    }
    let mut percent = false;
    if let Some(x) = s.strip_suffix('%') {
        percent = true;
        s = x.trim_end().to_string();
    }
    // The currency symbol, and the space that may part it from the number (`4,00 €`).
    let symbol = |c: char| c.is_whitespace() || matches!(c, '$' | '€' | '£' | '¥');
    s = s.trim_matches(symbol).to_string();
    if let Some(x) = s.strip_prefix('-') {
        neg = !neg;
        s = x.trim_start_matches(symbol).to_string();
    } else if let Some(x) = s.strip_prefix('+') {
        s = x.to_string();
    }
    if s.is_empty() {
        return None;
    }
    // Groups of digits have three (two before the last in India), so `12.5` isn't 125 where a
    // point groups them.
    let whole = s.split([region.decimal, 'e', 'E']).next().unwrap_or_default();
    let mut groups = whole.split(|c| region.is_group(c)).rev();
    let last = groups.next().unwrap_or_default();
    let before: Vec<usize> = groups.map(str::len).collect();
    let inner = if region.grouping == Grouping::Indian { 2..=3 } else { 3..=3 };
    if let Some((first, rest)) = before.split_last()
        && (last.len() != 3 || whole.starts_with('0') || !(1..=3).contains(first) || rest.iter().any(|n| !inner.contains(n)))
    {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut seen_decimal = false;
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_digit() {
            out.push(c);
        } else if c == region.decimal && !seen_decimal {
            seen_decimal = true;
            out.push('.');
        } else if region.is_group(c) && !seen_decimal && i > 0 {
            continue;
        } else if (c == 'e' || c == 'E') && !out.is_empty() {
            out.push('e');
        } else if (c == '-' || c == '+') && out.ends_with('e') {
            out.push(c);
        } else {
            return None;
        }
    }
    if !out.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: f64 = out.parse().ok()?;
    let n = if percent { n / 100.0 } else { n };
    let n = if neg { -n } else { n };
    n.is_finite().then_some(n)
}

/// Whether the numbers in raw text have a decimal point although `region` writes a comma: comma-separated
/// text, or some that read only that way (`12.5`), unless others read only the region's (`12,5`).
pub fn has_point_decimals(t: &super::QTable, region: &Region) -> bool {
    let mut point = t.comma_separated;
    for v in t.rows.iter().flatten() {
        let Value::Text(s) = v else { continue };
        if s.len() > 40 || !s.contains(['.', ',']) {
            continue;
        }
        match (parse_number(s, region), parse_number(s, &EN_US)) {
            (Some(_), None) => return false,
            (None, Some(_)) => point = true,
            _ => {}
        }
    }
    point
}

/// `hh:mm`, `hh:mm:ss`, with an optional AM/PM: the fraction of a day.
pub fn parse_time(t: &str) -> Option<f64> {
    let t = t.trim();
    let (clock, pm) = match t.to_ascii_lowercase() {
        s if s.ends_with("pm") => (t.get(..t.len().saturating_sub(2))?.trim(), Some(true)),
        s if s.ends_with("am") => (t.get(..t.len().saturating_sub(2))?.trim(), Some(false)),
        _ => (t, None),
    };
    let parts: Vec<&str> = clock.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let num = |s: &str| -> Option<f64> { if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == '.') { None } else { s.parse().ok() } };
    let mut h = num(parts.first()?)?;
    let m = num(parts.get(1)?)?;
    let s = match parts.get(2) {
        Some(x) => num(x)?,
        None => 0.0,
    };
    if let Some(pm) = pm {
        if !(1.0..=12.0).contains(&h) {
            return None;
        }
        h = h % 12.0 + if pm { 12.0 } else { 0.0 };
    }
    if h >= 24.0 || m >= 60.0 || s >= 60.0 {
        return None;
    }
    Some(gridcraft_core::date::time_fraction(h, m, s))
}

/// A date or date-time: ISO 8601 (`2026-03-04`, `2026-03-04T10:30:00Z`), or day, month and year
/// separated by `/`, `-` or `.` in `region`'s order, with an optional time. Returns the serial and
/// whether a time was given.
pub fn parse_datetime(t: &str, region: &Region, sys: DateSystem) -> Option<(f64, bool)> {
    let t = t.trim();
    if t.len() < 6 || t.len() > 40 || !t.starts_with(|c: char| c.is_ascii_digit()) {
        return month_name_date(t, region, sys);
    }
    numeric_date(t, region, sys).or_else(|| month_name_date(t, region, sys))
}

/// A date all in digits, with an optional time.
fn numeric_date(t: &str, region: &Region, sys: DateSystem) -> Option<(f64, bool)> {
    let (date_part, time_part) = match t.find(['T', ' ']) {
        Some(i) => (t.get(..i)?, Some(t.get(i + 1..)?.trim())),
        None => (t, None),
    };
    let sep = date_part.chars().find(|c| matches!(c, '-' | '/' | '.'))?;
    let parts: Vec<&str> = date_part.split(sep).collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.len() > 4 || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let n = |i: usize| -> Option<i64> { parts.get(i)?.parse().ok() };
    let (y, m, d) = if parts.first()?.len() == 4 {
        (n(0)?, n(1)?, n(2)?)
    } else {
        match region.date_order {
            DateOrder::Mdy => (n(2)?, n(0)?, n(1)?),
            DateOrder::Dmy => (n(2)?, n(1)?, n(0)?),
            DateOrder::Ymd => (n(0)?, n(1)?, n(2)?),
        }
    };
    let y = if parts.get(2).is_some_and(|p| p.len() <= 2) && parts.first().is_some_and(|p| p.len() <= 2) {
        if y < 30 { 2000 + y } else { 1900 + y }
    } else {
        y
    };
    if !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || !(1900..=9999).contains(&y)
        || d > i64::from(gridcraft_core::date::days_in_month(y as i32, m as u32))
    {
        return None;
    }
    let serial = serial_from_ymd(sys, y, m, d)?;
    match time_part {
        None => Some((serial, false)),
        Some(tp) => {
            // Drop a zone designator (`Z`, `+01:00`) and fractional seconds.
            let tp = tp.trim_end_matches('Z');
            let tp = match tp.rfind(['+', '-']) {
                Some(i) if i >= 5 => tp.get(..i)?,
                _ => tp,
            };
            let tp = tp.split('.').next().unwrap_or(tp);
            Some((serial + parse_time(tp)?, true))
        }
    }
}

/// `Mar 4, 2026`, `4-Mar-2026`, `4 marzo 2026`: dates with a month name, through the parser of
/// what a person types in `region`.
fn month_name_date(t: &str, region: &Region, sys: DateSystem) -> Option<(f64, bool)> {
    if !t.chars().any(char::is_alphabetic) || t.len() > 40 {
        return None;
    }
    let p = gridcraft_core::parse::parse_input_in(t, sys, region);
    let f = p.format?;
    let has_date = f.contains('d') || f.contains('y');
    match p.value {
        Value::Number(n) if has_date => Some((n, f.contains('h'))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_core::region::{self, EN_US as US_REGION};

    const S: DateSystem = DateSystem::D1900;
    const US: &Region = &US_REGION;

    #[test]
    fn numbers_parse_in_their_culture() {
        let us = region::lookup("en-US");
        let de = region::lookup("de-DE");
        let fr = region::lookup("fr-FR");
        assert_eq!(parse_number("1,234.5", us), Some(1234.5));
        assert_eq!(parse_number("1.234,5", de), Some(1234.5));
        assert_eq!(parse_number("1 234,5", fr), Some(1234.5));
        assert_eq!(parse_number("4,00 €", region::lookup("es-ES")), Some(4.0));
        assert_eq!(parse_number("(12)", us), Some(-12.0));
        assert_eq!(parse_number("$-3.5", us), Some(-3.5));
        assert_eq!(parse_number("12%", us), Some(0.12));
        assert_eq!(parse_number("1e3", us), Some(1000.0));
        assert_eq!(parse_number("12,34,567", region::lookup("en-IN")), Some(1_234_567.0));
        for bad in ["", "abc", "1.2.3", "--1", "1,2a", "e5", ".", "10 20", "1,2,345", "12,34,567"] {
            assert_eq!(parse_number(bad, us), None, "{bad}");
        }
    }

    #[test]
    fn dates_parse_in_their_culture() {
        let us = region::lookup("en-US");
        let de = region::lookup("de-DE");
        let d = serial_from_ymd(S, 2026, 3, 4).unwrap();
        assert_eq!(parse_datetime("2026-03-04", us, S), Some((d, false)));
        assert_eq!(parse_datetime("3/4/2026", us, S), Some((d, false)));
        assert_eq!(parse_datetime("04.03.2026", de, S), Some((d, false)));
        assert_eq!(parse_datetime("Mar 4, 2026", us, S), Some((d, false)));
        assert_eq!(parse_datetime("4-Mar-2026", us, S), Some((d, false)));
        let (dt, has_time) = parse_datetime("2026-03-04T12:00:00Z", us, S).unwrap();
        assert!(has_time && (dt - d - 0.5).abs() < 1e-9);
        assert_eq!(parse_datetime("2026-02-30", us, S), None);
        assert_eq!(parse_datetime("13/13/2026", us, S), None);
        assert_eq!(parse_time("6:30 PM"), Some(gridcraft_core::date::time_fraction(18.0, 30.0, 0.0)));
    }

    #[test]
    fn detection_and_conversion() {
        let col = |xs: &[&str]| xs.iter().map(|x| Value::text(*x)).collect::<Vec<_>>();
        assert_eq!(detect(col(&["1", "2", "", "30"]).iter(), US, S), ColType::Whole);
        assert_eq!(detect(col(&["1", "2.5"]).iter(), US, S), ColType::Number);
        assert_eq!(detect(col(&["TRUE", "false"]).iter(), US, S), ColType::Logical);
        assert_eq!(detect(col(&["2026-01-01", "2026-01-02"]).iter(), US, S), ColType::Date);
        assert_eq!(detect(col(&["2026-01-01 10:00", "2026-01-02 11:00"]).iter(), US, S), ColType::DateTime);
        assert_eq!(detect(col(&["North", "2"]).iter(), US, S), ColType::Text);
        assert_eq!(detect([Value::number(1.5)].iter(), US, S), ColType::Number);
        assert_eq!(detect([Value::number(1.5), Value::Error(CellError::NA)].iter(), US, S), ColType::Number);
        let us = US;
        assert_eq!(convert(&Value::text("2.5"), ColType::Whole, us, S), Value::number(2.0));
        assert_eq!(convert(&Value::text("3.5"), ColType::Whole, us, S), Value::number(4.0));
        assert_eq!(convert(&Value::text("x"), ColType::Number, us, S), Value::Error(CellError::Value));
        assert_eq!(convert(&Value::text(""), ColType::Number, us, S), Value::Empty);
        assert_eq!(convert(&Value::number(1.0), ColType::Text, us, S), Value::text("1"));
        assert_eq!(convert(&Value::text("TRUE"), ColType::Logical, us, S), Value::Bool(true));
        assert_eq!(convert(&Value::text("1,5"), ColType::Number, region::lookup("de-DE"), S), Value::number(1.5));
    }
}
