//! A web response read as columns and rows: a table of a page, CSV or JSON records.
//!
//! The first import and every refresh read a response the same way, so what an import accepted
//! refreshes. Data that is incomplete or can't be told apart from something else (a cut-off CSV, an
//! error page in place of a feed) is refused here, before the workbook is touched. No text becomes
//! a formula.

use std::collections::HashMap;
use std::fmt;

use gridcraft_core::{DateSystem, MAX_COLS, MAX_ROWS, MAX_TEXT_CHARS, Value};
use gridcraft_model::{NumFmt, WebFormat};
use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};

use super::WebResponse;
use super::pages::{self, PageTable};

/// Largest page read, in bytes.
const MAX_HTML_BYTES: usize = 16 << 20;
/// Most cells (rows × columns, blank ones included) read from a response.
pub(super) const MAX_CELLS: usize = 4_000_000;
/// Longest column name, in characters.
pub(super) const MAX_NAME_CHARS: usize = 255;

/// A value with the number format that shows it as the source wrote it, if it needs one.
pub(super) type Field = (Value, Option<NumFmt>);

/// A response's data. Every row is as wide as `columns`, whose names are unique and not blank.
#[derive(Debug)]
pub(super) struct WebData {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Field>>,
}

type Read<T> = std::result::Result<T, String>;

pub(super) const TOO_LARGE: &str = "it holds more data than a web table can take";
pub(super) const LONG_TEXT: &str = "it holds a text longer than a cell can take";
pub(super) const LONG_NAME: &str = "a column's heading is longer than 255 characters";
pub(super) const NO_TABLE: &str = "no table was found on the page (a page that fills its tables with a script can't be read)";
const GARBLED: &str = "it holds characters that can't be read in the character set it names";

/// The kind of data a response holds, when nobody said: by its content type, else by how it
/// starts, else by its address.
pub(super) fn sniff(url: &str, response: &WebResponse) -> &'static str {
    let kind = response.content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if kind.contains("html") {
        return "html";
    }
    if kind.contains("json") {
        return "json";
    }
    if kind.contains("csv") {
        return "csv";
    }
    // Past a byte order mark, and the zero bytes of UTF-16.
    let head = response.body.get(encoding_rs::Encoding::for_bom(&response.body).map_or(0, |(_, len)| len)..).unwrap_or_default();
    match head.iter().find(|b| !b.is_ascii_whitespace() && **b != 0) {
        Some(b'<') => "html",
        Some(b'[' | b'{') if !path_of(url).ends_with(".csv") => "json",
        _ => "csv",
    }
}

fn path_of(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase()
}

/// The character set a content type names.
fn charset(text: &str) -> Option<&'static encoding_rs::Encoding> {
    let named = text.split(';').skip(1).filter_map(|p| p.split_once('=')).find(|(name, _)| name.trim().eq_ignore_ascii_case("charset"));
    encoding_rs::Encoding::for_label(named?.1.trim().trim_matches(['"', '\'']).as_bytes())
}

/// A page as text: by its byte order mark, its content type or the character set it declares, else
/// as a text file is read. The flag tells that some of it couldn't be read, and shows as U+FFFD.
fn page_text(response: &WebResponse) -> (String, bool) {
    let body = &response.body;
    let own = || {
        let encoding = encoding_rs::Encoding::for_label(craft_html::declared_charset(body)?.as_bytes())?;
        // A page that can be read far enough to declare UTF-16 isn't in it: browsers take UTF-8.
        Some(if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE { encoding_rs::UTF_8 } else { encoding })
    };
    match charset(&response.content_type).or_else(own) {
        Some(encoding) => {
            let (text, _, garbled) = encoding.decode(body);
            (text.into_owned(), garbled)
        }
        None => (gridcraft_xlsx::decode_text(body), false),
    }
}

/// Delimited text as text: by its content type's charset, else as a CSV file is read.
fn csv_text(response: &WebResponse) -> Read<String> {
    match charset(&response.content_type).map(|encoding| encoding.decode(&response.body)) {
        Some((_, _, true)) => Err(GARBLED.into()),
        Some((text, ..)) => Ok(text.into_owned()),
        None => Ok(gridcraft_xlsx::decode_text(&response.body)),
    }
}

/// The names of a table's columns, as Insert Table gives them: a blank one is `ColumnN`, and a
/// repeated one takes a number. A name too long for a column is refused: cut short, it could be
/// another's.
fn column_names(raw: impl IntoIterator<Item = String>) -> Read<Vec<String>> {
    let (mut taken, mut suffix) = (std::collections::HashSet::new(), HashMap::<String, usize>::new());
    raw.into_iter()
        .enumerate()
        .map(|(i, raw)| {
            let base = raw.replace("\r\n", "\n");
            let base = if base.trim().is_empty() { format!("Column{}", i + 1) } else { base };
            let next = suffix.entry(base.to_lowercase()).or_insert(2);
            let mut name = base.clone();
            while !taken.insert(name.to_lowercase()) {
                name = format!("{base}{next}");
                *next += 1;
            }
            if name.chars().count() > MAX_NAME_CHARS { Err(LONG_NAME.to_string()) } else { Ok(name) }
        })
        .collect()
}

/// The page's tables, for a preview or for picking one.
pub(super) fn page_tables(response: &WebResponse) -> Read<Vec<PageTable>> {
    if response.body.len() > MAX_HTML_BYTES {
        return Err(TOO_LARGE.into());
    }
    let (text, garbled) = page_text(response);
    let mut tables = pages::tables(&text);
    // Filled out to their width, all of them together stay inside one table's limit: short rows
    // cost a page next to nothing.
    let mut left = MAX_CELLS;
    for t in &mut tables {
        match left.checked_sub(t.cells()) {
            Some(rest) => left = rest,
            None => t.whole = false,
        }
    }
    for t in tables.iter_mut().filter(|_| garbled) {
        t.garbled = t.holds('\u{FFFD}');
    }
    Ok(tables)
}

/// One page table's data. Its cells stay the text the page shows: whether `1,234` is a thousand or
/// one and a bit depends on the page, so nothing is guessed (`VALUE` and `NUMBERVALUE` convert it).
pub(super) fn page_data(table: &PageTable) -> Read<WebData> {
    if !table.whole {
        return Err("the page ended before the table did, or the table is too large".into());
    }
    if table.garbled {
        return Err(GARBLED.into());
    }
    let (names, rows) = table.data()?;
    if rows.is_empty() {
        return Err("the page's table has no rows (a page that fills its table with a script can't be read)".into());
    }
    let field = |t: String| (if t.is_empty() { Value::Empty } else { Value::text(t.as_str()) }, None);
    Ok(WebData { columns: column_names(names)?, rows: rows.into_iter().map(|r| r.into_iter().map(field).collect()).collect() })
}

/// `response` read as `format`.
pub(super) fn read(response: &WebResponse, format: &WebFormat, dates: DateSystem) -> Read<WebData> {
    match format {
        WebFormat::Html { table, occurrence } => {
            let tables = page_tables(response)?;
            let found = tables.iter().find(|t| t.name == *table && t.occurrence == *occurrence);
            page_data(found.ok_or("the page has no table with the saved name")?)
        }
        WebFormat::Csv => csv(&csv_text(response)?, dates),
        WebFormat::Json => json(&response.body),
    }
}

/// Whether a CSV field is read as what it spells: a year-first date, `TRUE` or `FALSE`, or a plain
/// number that keeps all its digits. Everything else stays the text it is, as it would be a guess
/// (`3/4/2026`, `1,234`, `MAR1`, `5%`) or lose something (`00123`, `+46…`, 20 digits). So a field
/// is read the same whatever the other fields hold, and a refresh can't give an old row a new value.
fn is_typed(field: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if field.eq_ignore_ascii_case("true") || field.eq_ignore_ascii_case("false") {
        return true;
    }
    if let Some((year, rest)) = field.split_once('-')
        && let Some((month, day)) = rest.split_once('-')
        && year.len() == 4
        && digits(year)
    {
        return digits(month) && day.starts_with(|c: char| c.is_ascii_digit());
    }
    let number = field.strip_prefix('-').unwrap_or(field);
    let (mantissa, exponent) = number.split_once(['e', 'E']).map_or((number, None), |(m, e)| (m, Some(e)));
    let (whole, fraction) = mantissa.split_once('.').map_or((mantissa, None), |(w, f)| (w, Some(f)));
    digits(whole)
        && whole.len() <= 15
        && (whole.len() == 1 || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|e| digits(e.trim_start_matches(['+', '-'])) && (fraction.is_some() || e.starts_with(['+', '-'])))
        && is_exact(number)
}

/// Whether a cell's number spells the same number as `text`, digit for digit: `1e-400` would be 0.
fn is_exact(text: &str) -> bool {
    text.parse::<f64>().is_ok_and(|n| n.is_finite() && decimal(text).is_some_and(|d| decimal(&format!("{n:e}")) == Some(d)))
}

/// The digits of a number without the zeros at either end, and the power of ten they are times.
fn decimal(text: &str) -> Option<(String, i64)> {
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let kept = digits.trim_end_matches('0');
    let power = exponent.parse::<i64>().ok()?.checked_sub(fraction.len() as i64)?.checked_add((digits.len() - kept.len()) as i64)?;
    Some(if kept.is_empty() { (String::new(), 0) } else { (kept.trim_start_matches('0').to_string(), power) })
}

/// Comma-separated records under a heading. Refused when one is shorter or longer than the first, a
/// blank line comes between records (in a table wider than one column) or a quoted field is never
/// closed: a download that was cut off, or text that is no CSV.
fn csv(text: &str, dates: DateSystem) -> Read<WebData> {
    const NOT_CSV: &str = "it isn't comma-separated text with a heading for every column and the same number of fields on every line";
    // A noncharacter, which exchanged text doesn't use, as a last record: an open quote runs to
    // the end of the text and swallows it, which is how one is told.
    const END: &str = "\u{FDD0}";
    let mut sealed = String::with_capacity(text.len() + 4);
    sealed.push_str(text);
    if !text.is_empty() && !text.ends_with(['\r', '\n']) {
        sealed.push('\n');
    }
    sealed.push_str(END);
    let field = |f: &str| match f.trim() {
        "" => (Value::Empty, None),
        typed if is_typed(typed) => {
            let read = gridcraft_core::parse::parse_input(typed, dates);
            (read.value, read.format.map(NumFmt::new))
        }
        _ => (Value::text(f), None),
    };
    let mut header: Option<Vec<String>> = None;
    let mut rows: Vec<Vec<Field>> = Vec::new();
    let (mut blanks, mut ended, mut refused) = (0usize, false, None);
    craft_csv::parse_records(&sealed, ',', '"', MAX_COLS as usize + 1, |record| {
        if record == [END] && !ended {
            ended = true;
            return true;
        }
        if record.iter().any(|f| f.len() > MAX_TEXT_CHARS && f.encode_utf16().count() > MAX_TEXT_CHARS) {
            refused = Some(LONG_TEXT);
        } else if ended {
            refused = Some(NOT_CSV);
        } else if let Some(header) = &header {
            if record == [""] {
                blanks += 1;
            } else if record.len() != header.len() || (blanks > 0 && header.len() > 1) {
                refused = Some(NOT_CSV);
            } else if (rows.len() + blanks + 1).saturating_mul(header.len()) > MAX_CELLS || rows.len() + blanks + 1 >= MAX_ROWS as usize {
                refused = Some(TOO_LARGE);
            } else {
                rows.extend(std::iter::repeat_n(vec![(Value::Empty, None)], std::mem::take(&mut blanks)));
                rows.push(record.iter().map(|f| field(f)).collect());
            }
        } else if record == [""] || record.len() > MAX_COLS as usize {
            refused = Some(NOT_CSV);
        } else {
            header = Some(record.iter().map(|f| f.to_string()).collect());
        }
        refused.is_none()
    });
    if let Some(why) = refused {
        return Err(why.into());
    }
    let header = header.filter(|_| ended).ok_or(NOT_CSV)?;
    if matches!(header.as_slice(), [one] if one.contains([';', '\t'])) {
        return Err("its fields are separated by semicolons or tabs; only commas are read".into());
    }
    Ok(WebData { columns: column_names(header)?, rows })
}

/// JSON records: an array of flat objects. The columns are the names the records use, in the order
/// they first come up; a record without one leaves its cell blank. A string stays text as written,
/// never a date or number, and so does a whole number too long for a cell to hold exactly.
fn json(body: &[u8]) -> Read<WebData> {
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let mut columns = Columns::default();
    let mut de = serde_json::Deserializer::from_slice(body);
    let rows = Records { columns: &mut columns }.deserialize(&mut de).and_then(|rows| de.end().map(|()| rows));
    // The parser's own message can quote the data, so it isn't passed on.
    let rows = rows.map_err(|_| columns.refused.unwrap_or("it isn't a JSON array of records without lists or records inside them"))?;
    let names = columns.names;
    // Two names a table can't tell apart, or a blank one, would be renamed by their order, which a
    // later response may change.
    if column_names(names.iter().cloned())? != names {
        return Err("its records use names that a table's columns can't have".into());
    }
    let rows = rows
        .into_iter()
        .map(|sparse| {
            let mut row: Vec<Field> = vec![(Value::Empty, None); names.len()];
            for (at, value) in sparse {
                if let Some(field) = row.get_mut(at) {
                    field.0 = value;
                }
            }
            row
        })
        .collect();
    Ok(WebData { columns: names, rows })
}

#[derive(Default)]
struct Columns {
    names: Vec<String>,
    at: HashMap<String, usize>,
    /// Why the records were refused, when it isn't their form.
    refused: Option<&'static str>,
}

/// The top-level array.
struct Records<'a> {
    columns: &'a mut Columns,
}

type Sparse = Vec<(usize, Value)>;

impl<'de> DeserializeSeed<'de> for Records<'_> {
    type Value = Vec<Sparse>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Records<'_> {
    type Value = Vec<Sparse>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an array of records")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error> {
        let mut rows = Vec::new();
        while let Some(row) = seq.next_element_seed(Record { columns: self.columns })? {
            rows.push(row);
            // Counted as the rows will be stored, so sparse records can't grow into a huge table.
            if rows.len() >= MAX_ROWS as usize || rows.len().saturating_mul(self.columns.names.len()) > MAX_CELLS {
                self.columns.refused = Some(TOO_LARGE);
                return Err(A::Error::custom(TOO_LARGE));
            }
        }
        Ok(rows)
    }
}

/// One record: a flat object that names each field once.
struct Record<'a> {
    columns: &'a mut Columns,
}

impl<'de> DeserializeSeed<'de> for Record<'_> {
    type Value = Sparse;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Record<'_> {
    type Value = Sparse;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a record")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
        let mut row = Sparse::new();
        let mut seen = std::collections::HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            let at = match self.columns.at.get(&key) {
                Some(at) => *at,
                None if self.columns.names.len() >= MAX_COLS as usize => {
                    self.columns.refused = Some(TOO_LARGE);
                    return Err(A::Error::custom(TOO_LARGE));
                }
                None => {
                    self.columns.names.push(key.clone());
                    self.columns.at.insert(key, self.columns.names.len() - 1);
                    self.columns.names.len() - 1
                }
            };
            if !seen.insert(at) {
                return Err(A::Error::custom("a field given twice"));
            }
            let value: Value = map.next_value_seed(Scalar)?;
            if let Value::Text(t) = &value
                && t.len() > MAX_TEXT_CHARS
                && t.encode_utf16().count() > MAX_TEXT_CHARS
            {
                self.columns.refused = Some(LONG_TEXT);
                return Err(A::Error::custom(LONG_TEXT));
            }
            // Past the whole numbers a cell keeps apart, and written in a way JSON's reader doesn't
            // keep the digits of (`9007199254740993.0`).
            if matches!(value, Value::Number(n) if n.fract() == 0.0 && n.abs() >= (1u64 << f64::MANTISSA_DIGITS) as f64) {
                self.columns.refused = Some("it holds a whole number too long to keep");
                return Err(A::Error::custom("a number too long"));
            }
            row.push((at, value));
        }
        if row.is_empty() {
            return Err(A::Error::custom("a record without fields"));
        }
        Ok(row)
    }
}

/// A whole number, or its digits as text when a cell's number can't tell it from its neighbours.
fn whole(size: u64, number: f64, digits: impl fmt::Display) -> Value {
    if size < 1 << f64::MANTISSA_DIGITS { Value::number(number) } else { Value::text(digits.to_string()) }
}

/// One field's value, kept as the type JSON gave it; `null` and an empty string are blank.
struct Scalar;

impl<'de> DeserializeSeed<'de> for Scalar {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl Visitor<'_> for Scalar {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string, number, boolean or null")
    }

    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(whole(v.unsigned_abs(), v as f64, v))
    }

    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(whole(v, v as f64, v))
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Ok(Value::number(v))
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(if v.is_empty() { Value::Empty } else { Value::text(v) })
    }

    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Empty)
    }
}
