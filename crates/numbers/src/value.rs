//! Cell records and their value grammars.
//!
//! Everything in this module comes from the behaviour specification (§3, §3b,
//! §3c and §16 of the findings file), verified against our own fixture bytes:
//!
//! * A cell record sits in the row's field-6 buffer at the byte offset its
//!   column has in the column index array (field 7), and starts `05 <kind>`.
//! * Kinds: 0 empty, 2 number, 3 text, 5 date/time, 7 duration, 8 error,
//!   10 the kind-10 currency footprint. Only 0, 2, 3 and 5 have proven value
//!   bytes the reader returns; 7 and 8 are refused by name, anything else by
//!   number. The measured currency footprints are kind 10, and kind 2 with a
//!   non-zero byte 4; kind 2 with a non-zero byte 10 is a byte pattern no
//!   measurement attributes to anything, and refuses as unproven.
//! * Offset 8 is a class byte and offset 9 a flags byte; bit 1 of the flags
//!   marks a computed cell (a typed number carries `0x30` there, the same
//!   cell as a formula result `0x32`; text types `0x10` against `0x12`,
//!   dates `0x90` against `0x92`). Every formula-valued cell carries its
//!   6005 entry number as a u32 directly after the value bytes.
//! * Bytes 2 to 7 and 10 to 11 carry measured values with no proven meaning:
//!   a formatted number carries byte 6 = `01`, five measured date records
//!   carry byte 4 = `02`. Only the two gates above key on them; every other
//!   kind ignores them and decodes normally, because refusing them would
//!   refuse real date cells for a byte whose meaning nobody has measured.
//! * The value bytes start at offset 12: a 16-byte decimal128 for a number, a
//!   4-byte little-endian shared-string index for text, an 8-byte
//!   little-endian float64 (seconds since 2001-01-01) for a date or a
//!   time of day (§16: kind 5 is the epoch space; a duration is the distinct
//!   kind 7, raw seconds with no epoch, and is refused — the two are never
//!   one "seconds" type).
//! * Whatever u32 slots follow the value are the record's tail. In a typed
//!   record they are references into tables the reader does not walk; in a
//!   computed record the first of them is the formula entry number. They are
//!   opaque and reported as stored.

use std::sync::Arc;

use crate::error::{Error, FormatError, Refusal};

/// The proven kind bytes, named.
pub const KIND_EMPTY: u8 = 0;
pub const KIND_NUMBER: u8 = 2;
pub const KIND_TEXT: u8 = 3;
pub const KIND_DATE: u8 = 5;
pub const KIND_DURATION: u8 = 7;
pub const KIND_ERROR: u8 = 8;
/// Kind 10: one of the measured currency footprints. "currency is kind 10"
/// does not generalise — one currency shape rides on kind 2 (see §16).
pub const KIND_CURRENCY: u8 = 10;

/// The computed flag: bit 1 of the offset-9 flags byte marks the cell's value
/// as a formula result, whatever the kind.
const COMPUTED_BIT: u8 = 0x02;

/// A cell read from a table, with the u32 slots the record carries after its
/// value. The tail is opaque: its slots reference tables (style, format)
/// whose grammar is unproven, and in a computed record the first slot is the
/// formula entry number. They are reported exactly as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub value: CellValue,
    /// The little-endian u32 slots following the value, as stored.
    pub tail_u32s: Box<[u32]>,
}

/// A cell's proven content. A date and a time of day share the kind-5 epoch
/// space (seconds since 2001-01-01), so one variant carries both; the tail
/// slots are what would tell a caller which one the document shows. A
/// duration is NOT this type: it is the distinct kind 7, raw seconds with no
/// epoch, and the reader refuses it as its own thing.
#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    /// No value: the column's slot read `0xFFFF`, the row had no record,
    /// or the stored record was kind 0 — the empty cell of the storage,
    /// whose extra slots, if any, are still reported in `tail_u32s`.
    Empty,
    /// Shared text, resolved through the table's string list.
    Text(Arc<str>),
    /// An exact IEEE-754-2008 decimal128 number (§3b).
    Number(Number),
    /// A date or a time of day: seconds since 2001-01-01, stored float64
    /// (§3c, §16). Never a duration — kind 7 has no epoch and is refused.
    Date(Date),
}

impl Cell {
    pub fn empty() -> Cell {
        Cell { value: CellValue::Empty, tail_u32s: Box::new([]) }
    }
}

/// A decimal128 value decoded exactly: `(-1)^negative × coefficient ×
/// 10^exponent`, the semantic value §3b defines. Keeping the decimal exact
/// matters — §10 measured that binary64 can only claim to be "accurate",
/// never "exact", for values above 2^53. Note §16's precision finding: the
/// import path parses an IEEE double before storing, so an imported number
/// carries at most 15 significant digits; the reader decodes whatever the
/// storage holds, exactly, and claims nothing about who wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number {
    pub negative: bool,
    pub coefficient: u128,
    pub exponent: i32,
}

/// 10^34: the first number a decimal128 coefficient cannot legitimately
/// hold. The format keeps 34 digits, so every 34-digit value below this
/// ceiling is legitimate — a 34-digit string of nines included.
const MAX_COEFFICIENT: u128 = 10_000_000_000_000_000_000_000_000_000_000_000;

impl Number {
    /// The value widened to binary64. The decimal text is handed to the
    /// standard parser, so the result is the correctly rounded double. A zero
    /// coefficient keeps the record's sign, so a stored negative zero stays
    /// negative here.
    pub fn to_f64(&self) -> f64 {
        if self.coefficient == 0 {
            return if self.negative { -0.0 } else { 0.0 };
        }
        let text = format!("{}e{}", self.coefficient, self.exponent);
        let magnitude = text.parse::<f64>().unwrap_or(f64::INFINITY);
        if self.negative { -magnitude } else { magnitude }
    }
}

impl std::fmt::Display for Number {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sign = if self.negative { "-" } else { "" };
        write!(f, "{sign}{}e{}", self.coefficient, self.exponent)
    }
}

/// A date or time of day: the stored float64 seconds since 2001-01-01
/// 00:00:00 (the kind-5 epoch space, §16), plus the calendar instant when
/// chrono can name one. Durations (kind 7, raw seconds, no epoch) are a
/// different kind and are refused, never folded into this type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Date {
    /// Seconds since 2001-01-01 00:00:00, exactly as stored.
    pub seconds: f64,
}

/// Seconds from the format's 2001-01-01 epoch (§3c) to the Unix epoch
/// chrono's `from_timestamp` counts from. A test derives it from chrono.
const EPOCH_2001_TO_UNIX: i64 = 978_307_200;

impl Date {
    /// The instant on the UTC calendar — the calendar [`Date::seconds`] counts
    /// from — or `None` when the stored value is not finite or lies outside
    /// chrono's named range. The raw seconds always stay available, so a
    /// conversion failure never stands in for the stored value.
    pub fn to_utc(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        if !self.seconds.is_finite() {
            return None;
        }
        // The stored value is split BEFORE the epoch offset is added. In
        // binary64 the epoch's magnitude, 978,307,200, is spaced 2^-22
        // seconds apart, so adding first would erase any fraction finer
        // than about 238 ns — a 50 ns date would read as its whole second.
        let whole = self.seconds.floor();
        let fraction = self.seconds - whole;
        // Outside the range an i64 can name, chrono has no instant for the
        // value either; the raw seconds stay available to the caller.
        if whole < i64::MIN as f64 || whole > i64::MAX as f64 {
            return None;
        }
        let mut secs = whole as i64;
        // `floor` leaves the fraction in [0, 1) even for negative stored
        // values, so a negative fraction lands in the second BELOW, which
        // is the calendar's own convention.
        let mut nanos = (fraction * 1e9).round();
        if nanos >= 1e9 {
            // The fraction rounded up to a whole second; `from_timestamp`
            // takes at most 999,999,999 ns, so carry the second here.
            nanos -= 1e9;
            secs += 1;
        }
        let secs = secs.checked_add(EPOCH_2001_TO_UNIX)?;
        chrono::DateTime::<chrono::Utc>::from_timestamp(secs, nanos as u32)
    }
}

/// The strings one table resolves text cells against, indexed by the u32 a
/// text cell stores. The list is the package's shared string part: a type-6005
/// object holding `{index, …, string}` entries (§3b: a text edit "appends a
/// 3-byte entry `08 <n> 1a <len> <utf8>`" — index first, then a field-3
/// UTF-8 string, one-based as the fixtures read).
#[derive(Debug)]
pub struct StringList {
    entries: std::collections::BTreeMap<u32, Arc<str>>,
}

impl StringList {
    /// What one retained string entry costs beyond its text bytes: the
    /// `Arc<str>` header, the map node and amortized growth — charged
    /// before the entry is kept, like every other retained structure.
    const ENTRY_RETENTION_OVERHEAD: usize = 64;

    /// Reads a type-6005 common-data-list payload into an index map. Entries
    /// without a string field carry no text and are left out; an entry that
    /// claims the index of an earlier one is a malformed list.
    pub fn parse(identifier: u64, payload: &[u8], charge: &mut dyn FnMut(usize) -> Result<(), Error>) -> Result<StringList, Error> {
        let mut entries = std::collections::BTreeMap::new();
        let malformed = |detail: String| Error::from(FormatError::ObjectPayload { object: "data list".to_string(), identifier, detail });
        for item in crate::stream::fields(payload, "DataList") {
            let (number, value) = item.map_err(malformed)?;
            if number == 3 && !matches!(value, crate::stream::Field::Bytes(_)) {
                return Err(malformed(format!("data list field 3 arrives on the {} wire type; length-delimited expected", value.wire_name())));
            }
            let (3, crate::stream::Field::Bytes(entry)) = (number, &value) else { continue };
            let mut index: Option<u64> = None;
            let mut text: Option<&str> = None;
            for item in crate::stream::fields(entry, "string entry") {
                let (g, v) = item.map_err(malformed)?;
                match (g, &v) {
                    (1, crate::stream::Field::Varint(v)) => crate::stream::set_once_u64(&mut index, *v, 1).map_err(malformed)?,
                    (3, crate::stream::Field::Bytes(v)) => {
                        // The text stays BORROWED from the payload here:
                        // validation and duplicate comparison need no
                        // second copy. The retained `Arc<str>` is created
                        // below, after the index checks and the charge —
                        // an entry the budget cannot pay for, or one with
                        // no index at all, allocates nothing of its own.
                        let seen = std::str::from_utf8(v).map_err(|_| malformed("string entry is not UTF-8".to_string()))?;
                        match text {
                            None => text = Some(seen),
                            Some(held) if held == seen => {}
                            Some(held) => {
                                return Err(malformed(format!(
                                    "field 3 is declared twice with different text values ({} characters then {} characters)",
                                    held.len(),
                                    seen.len()
                                )));
                            }
                        }
                    }
                    (1 | 3, other) => {
                        return Err(malformed(format!(
                            "string entry field {g} arrives on the {} wire type; {}",
                            other.wire_name(),
                            if g == 1 { "varint expected" } else { "length-delimited expected" }
                        )));
                    }
                    _ => {}
                }
            }
            if let (Some(raw), Some(text)) = (index, text) {
                let index = u32::try_from(raw).map_err(|_| malformed(format!("string index {raw} is past the addressable range")))?;
                charge(text.len() + Self::ENTRY_RETENTION_OVERHEAD)?;
                if entries.insert(index, Arc::<str>::from(text)).is_some() {
                    return Err(malformed(format!("string index {index} appears twice")));
                }
            }
        }
        Ok(StringList { entries })
    }

    pub fn get(&self, index: u32) -> Option<&Arc<str>> {
        self.entries.get(&index)
    }
}

/// The text behind a cell's string index, or the proven refusal naming the
/// index the table's list does not hold.
pub fn resolve_string(list: Option<&StringList>, index: u32) -> Result<Arc<str>, Error> {
    let list = list.ok_or(Refusal::StringListMissing)?;
    list.get(index).cloned().ok_or_else(|| Refusal::StringIndexMissing { index }.into())
}

/// Decodes the cell record that starts at `offset` in a row buffer. Semantic
/// gates (formula, currency, unproven header byte, duration, error, unknown
/// kind) refuse with [`Refusal`]; a record that breaks the proven byte layout
/// reports a [`FormatError`].
pub fn decode_record(buffer: &[u8], offset: usize, strings: Option<&StringList>) -> Result<Cell, Error> {
    let bad = |detail: String| Error::from(FormatError::CellRecord { detail });
    let record = buffer.get(offset..).ok_or_else(|| bad(format!("cell offset {offset} runs past the buffer")))?;
    let head = *record.first().ok_or_else(|| bad("cell offset points past the buffer end".to_string()))?;
    if head != 0x05 {
        return Err(bad(format!("cell record starts {head:#04x}, not the proven 05")));
    }
    let kind = *record.get(1).ok_or_else(|| bad("cell record lacks a kind byte".to_string()))?;
    // Measured over the 12,521 records the 49 files in the sweep decode, none
    // is shorter than 16 bytes, so the flags byte at offset 9 — the computed
    // gate — is present for every kind.
    let flags = *record.get(9).ok_or_else(|| bad("cell record is shorter than its flags byte".to_string()))?;
    match kind {
        // An empty record with the computed bit is a formula cell that stores
        // no value: still a formula cell, never a silent empty.
        KIND_EMPTY if flags & COMPUTED_BIT != 0 => Err(Refusal::FormulaCell { kind, flag: flags, entry: None }.into()),
        // Across the 49 files in the sweep and the 12,521 records they decode,
        // exactly one kind-0 record appears: in `G1.numbers`, an
        // application-written document, and it is not the bare 12-byte header.
        // It spans 20 bytes — the header, then two slots holding 3 and 9 — so
        // the longer shape is the one the corpus actually holds, not a
        // hypothetical. Those extra slots are STORED bytes, and the `Cell`
        // contract reports stored tail slots as stored, never drops them: the
        // reader has no proof that an empty cell's tail carries nothing.
        KIND_EMPTY => {
            let tail = tail_u32s(record, 12)?;
            Ok(Cell { value: CellValue::Empty, tail_u32s: tail })
        }
        KIND_DURATION => Err(Refusal::DurationCell.into()),
        // Errors are kind 8, class `00`, flags `02`, and hold no value
        // bytes — the record's only content after the header is the formula
        // entry u32 at offset 12, and the three errors are byte-identical
        // apart from it.
        KIND_ERROR => {
            let entry = record.get(12..16).and_then(|w| <[u8; 4]>::try_from(w).ok()).map(u32::from_le_bytes);
            Err(Refusal::ErrorCell { entry }.into())
        }
        // The kind-10 currency footprint (class `01`/flags `50` in our
        // measurement) is refused as a whole. The byte quoted alongside it
        // is one observed value at a measured difference position — the
        // measurement proves no byte carries the currency symbol, and the
        // message must not imply otherwise.
        KIND_CURRENCY => Err(Refusal::CurrencyCell { kind, marker: record.get(6).map(|value| (6, *value)) }.into()),
        KIND_NUMBER | KIND_TEXT | KIND_DATE => {
            // The euro currency footprint: a kind-2 record with a non-zero
            // byte 4. Five measured date records carry byte 4 = `02` too,
            // which is why the gate holds to kind 2 — on any other kind the
            // byte belongs to the format domain, is ignored, and the cell
            // reads (refining it wider would refuse real dates).
            if kind == KIND_NUMBER
                && let Some(&b4) = record.get(4)
                && b4 != 0
            {
                return Err(Refusal::CurrencyCell { kind, marker: Some((4, b4)) }.into());
            }
            if flags & COMPUTED_BIT != 0 {
                // Every formula-valued cell carries its 6005 entry number as
                // a u32 directly after the value bytes — offset 16 after the
                // 4-byte string index, offset 28 after the 16-byte
                // decimal128. A date record's entry slot is unobserved, so it
                // is not reported; the kind and flag still say what was
                // found.
                let entry_at = match kind {
                    KIND_TEXT => 16,
                    KIND_NUMBER => 28,
                    _ => return Err(Refusal::FormulaCell { kind, flag: flags, entry: None }.into()),
                };
                let entry = record.get(entry_at..entry_at + 4).and_then(|w| <[u8; 4]>::try_from(w).ok()).map(u32::from_le_bytes);
                return Err(Refusal::FormulaCell { kind, flag: flags, entry }.into());
            }
            // Kind 2 with a non-zero byte 10: the same bytes are the sterling
            // currency cell and the static zero the application stores for a
            // formula it dropped at import, and no measurement tells them
            // apart. It refuses, and the refusal names the byte instead of
            // claiming a currency no measurement ties it to.
            if kind == KIND_NUMBER
                && let Some(&b10) = record.get(10)
                && b10 != 0
            {
                return Err(Refusal::UnprovenHeaderByte { at: 10, value: b10 }.into());
            }
            match kind {
                KIND_NUMBER => {
                    let value: &[u8; 16] = record
                        .get(12..28)
                        .ok_or_else(|| bad("number record is shorter than its decimal128".to_string()))?
                        .try_into()
                        .map_err(|_| bad("decimal128 window".to_string()))?;
                    let number = decode_decimal128(value)?;
                    let tail = tail_u32s(record, 28)?;
                    Ok(Cell { value: CellValue::Number(number), tail_u32s: tail })
                }
                KIND_TEXT => {
                    let index_at = record.get(12..16).ok_or_else(|| bad("text record is shorter than its string index".to_string()))?;
                    let index = u32::from_le_bytes(index_at.try_into().map_err(|_| bad("string index window".to_string()))?);
                    let text = resolve_string(strings, index)?;
                    let tail = tail_u32s(record, 16)?;
                    Ok(Cell { value: CellValue::Text(text), tail_u32s: tail })
                }
                _ => {
                    let seconds_at = record.get(12..20).ok_or_else(|| bad("date record is shorter than its float64".to_string()))?;
                    let seconds = f64::from_le_bytes(seconds_at.try_into().map_err(|_| bad("float64 window".to_string()))?);
                    if !seconds.is_finite() {
                        return Err(Refusal::SpecialDate { seconds }.into());
                    }
                    let tail = tail_u32s(record, 20)?;
                    Ok(Cell { value: CellValue::Date(Date { seconds }), tail_u32s: tail })
                }
            }
        }
        kind => Err(Refusal::UnknownKind { kind }.into()),
    }
}

/// Every whole u32 slot following the value. A record that ends mid-slot is
/// truncated input, reported rather than dropped quietly.
fn tail_u32s(record: &[u8], at: usize) -> Result<Box<[u32]>, Error> {
    let bad = |detail: String| Error::from(FormatError::CellRecord { detail });
    let tail = record.get(at..).ok_or_else(|| bad("record is shorter than its value".to_string()))?;
    if !tail.len().is_multiple_of(4) {
        return Err(bad(format!("{} trailing bytes are not whole u32 slots", tail.len())));
    }
    Ok(tail.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect())
}

/// Decodes one IEEE-754-2008 decimal128 in Binary Integer Decimal, stored
/// little endian (§3b, verified against the record table in §3): sign bit
/// 127, a 14-bit exponent biased by 6176 in bits 126 to 113, and the
/// coefficient in bits 112 to 0. The `110`/`111` continuation form named in
/// the specification has never appeared in a measured value and its field
/// positions are unproven, so it refuses by name rather than by a guessed
/// bit layout — every value our documents store uses the plain form, and the
/// import path cannot produce the wider coefficients that form encodes.
fn decode_decimal128(bytes: &[u8; 16]) -> Result<Number, Error> {
    let value = u128::from_le_bytes(*bytes);
    let negative = value >> 127 == 1;
    // The three combination bits at 126..124 pick the form.
    let combo = u8::try_from((value >> 124) & 0b111).unwrap_or(0b111);
    if combo & 0b110 == 0b110 {
        return Err(Refusal::ContinuationFormNumber { combo }.into());
    }
    // The plain form: bits 126..125 are not both set, so the 14-bit exponent
    // field (bits 126..113) cannot read all ones — the special-value
    // encoding lives behind the refused continuation forms.
    let exponent_field = u32::try_from((value >> 113) & 0x3fff).unwrap_or(0);
    let coefficient = value & ((1u128 << 113) - 1);
    finish(negative, coefficient, exponent_field as i32 - 6176)
}

fn finish(negative: bool, coefficient: u128, exponent: i32) -> Result<Number, Error> {
    // The plain form can hold coefficients up to 2^113 - 1, a slice past
    // 10^34 — the first number no decimal128 value can legitimately be.
    // Every 34-digit coefficient below the ceiling is legitimate, ours
    // included; nothing at or above it was ever measured, so it refuses.
    if coefficient >= MAX_COEFFICIENT {
        return Err(Refusal::NonCanonicalNumber { coefficient }.into());
    }
    Ok(Number { negative, coefficient, exponent })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_seconds_survive_the_epoch_offset() {
        // The epoch adds 978,307,200 seconds; in binary64 that magnitude is
        // spaced 2^-22 seconds apart, so an epoch-then-split conversion
        // erases anything finer than ~238 ns. 50 ns must survive.
        let fine = Date { seconds: 0.000_000_05 };
        let instant = fine.to_utc().expect("a representable instant");
        assert_eq!(instant.timestamp_subsec_nanos(), 50, "the fraction was not rounded away by the epoch offset");
        // The same second without the fraction names the same whole second,
        // so the two differ only in nanoseconds.
        let whole = Date { seconds: 0.0 }.to_utc().expect("the epoch instant");
        assert_eq!(instant.timestamp(), whole.timestamp(), "the same whole second");

        // A fraction that rounds up to a whole second carries into it —
        // chrono has no 1,000,000,000-nanosecond field value.
        let carried = Date { seconds: 0.999_999_999_9 }.to_utc().expect("a representable instant");
        assert_eq!(carried.timestamp(), whole.timestamp() + 1, "the rounded nanoseconds carry");
        assert_eq!(carried.timestamp_subsec_nanos(), 0, "nothing is left in the fraction");

        // Negative fractions land below their whole second, never above it.
        let before = Date { seconds: -0.5 }.to_utc().expect("a representable instant");
        assert_eq!(before.timestamp(), whole.timestamp() - 1, "the floor of a negative fraction is the second before");
        assert_eq!(before.timestamp_subsec_nanos(), 500_000_000, "half a second, measured from the earlier second");
    }

    /// Rebuilds a plain-form decimal128 the way the fixtures store one, so a
    /// broken bit layout fails here before it ever reaches a file test.
    fn bid_le(coefficient: u128, exponent_bias: u128, negative: bool) -> [u8; 16] {
        assert!(coefficient < 1 << 113);
        let mut value = coefficient | (exponent_bias << 113);
        if negative {
            value |= 1 << 127;
        }
        value.to_le_bytes()
    }

    #[test]
    fn plain_forms_decode() {
        // 75 as the fixtures store it: coefficient 75, unbiased exponent 0
        // (biased 6176), which is record bytes `4b 00 … 40 30` (§3).
        let n = decode_decimal128(&bid_le(75, 6176, false)).ok();
        assert_eq!(n.map(|n| (n.coefficient, n.exponent, n.to_f64())), Some((75, 0, 75.0)));
        // The §3c worked example 1234.5 = 12345e-1.
        let n = decode_decimal128(&bid_le(12345, 6176 - 1, false)).ok();
        assert_eq!(n.map(|n| n.to_f64()), Some(1234.5));
        // A negative value keeps its sign.
        let n = decode_decimal128(&bid_le(2, 6176, true)).ok();
        assert_eq!(n.map(|n| n.to_f64()), Some(-2.0));
        // A 34-digit string of nines is legitimate: the ceiling is 10^34,
        // the first 35-digit number, not 34 digits themselves.
        let nine = MAX_COEFFICIENT - 1;
        match finish(false, nine, 0) {
            Ok(Number { coefficient, .. }) => assert_eq!(coefficient, nine),
            other => panic!("a 34-digit string of nines is legitimate, got {other:?}"),
        }
    }

    #[test]
    fn the_continuation_form_refuses_by_name() {
        // Combination bits 110 with an arbitrary exponent and coefficient:
        // the form the specification names but no measured value uses.
        let mut bytes = [0u8; 16];
        bytes[..4].copy_from_slice(&0b110u32.to_le_bytes());
        let mut wide = u128::from_le_bytes(bytes);
        wide |= 0b110u128 << 124;
        let err = decode_decimal128(&wide.to_le_bytes()).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::ContinuationFormNumber { combo: 0b110 }))), "{err:?}");
        // 111 is the other continuation combination.
        wide = 0b111u128 << 124;
        let err = decode_decimal128(&wide.to_le_bytes()).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::ContinuationFormNumber { combo: 0b111 }))), "{err:?}");
    }

    #[test]
    fn a_non_canonical_coefficient_refuses() {
        // A plain-form coefficient at the ceiling is non-canonical; one
        // just below it is a legitimate 34-digit number (tested above).
        assert!(matches!(finish(false, MAX_COEFFICIENT, 0), Err(Error::Refusal(Refusal::NonCanonicalNumber { .. }))));
    }

    #[test]
    fn records_gate_on_the_computed_flag() {
        // The L_amp formula record: kind 3 text whose offset-9 flag carries
        // bit 1 (0x12 where a typed cell carries 0x10), with the formula
        // entry number in the extra u32 (§13).
        let record: Vec<u8> = [
            0x05, 0x03, 0, 0, 0, 0, 0, 0, 0x08, 0x12, 0x02, 0x00, 0x03, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x01, 0x00,
            0x00, 0x00,
        ]
        .into();
        let err = decode_record(&record, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::FormulaCell { kind: 3, flag: 0x12, entry: Some(2) }))), "{err:?}");
    }

    #[test]
    fn a_computed_empty_record_is_no_empty_cell() {
        // Kind 0 with the computed bit: a formula that stores nothing. It
        // must refuse as the formula it is, not read as an empty cell.
        let record: Vec<u8> = [0x05, 0x00, 0, 0, 0, 0, 0, 0, 0x00, COMPUTED_BIT, 0, 0].into();
        let err = decode_record(&record, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::FormulaCell { kind: 0, .. }))), "{err:?}");
        // The corpus's one decoded kind-0 record carries flags `90` (measured,
        // `G1.numbers`); `00` and `30` are probe values, not corpus values —
        // the gate reads every flag value the same way.
        for flag in [0x00u8, 0x90, 0x30] {
            let record: Vec<u8> = [0x05, 0x00, 0, 0, 0, 0, 0, 0, 0x00, flag, 0, 0].into();
            assert_eq!(decode_record(&record, 0, None).ok(), Some(Cell::empty()), "kind 0 flag {flag:#04x} reads empty");
        }
    }

    #[test]
    fn an_empty_record_with_tail_slots_reports_them_stored() {
        // The one kind-0 record the corpus decodes, measured out of
        // `G1.numbers` through this reader's own row walk: a 20-byte record,
        // flags `90`, then two slots holding 3 and 9. The cell is empty and
        // both slots come back — the reader does not decide that an empty
        // cell's tail is meaningless.
        let record: Vec<u8> = [0x05, 0x00, 0, 0, 0, 0, 0x08, 0, 0, 0x90, 0, 0, 3, 0, 0, 0, 9, 0, 0, 0].into();
        let cell = decode_record(&record, 0, None).expect("a kind-0 record reads as an empty cell");
        assert_eq!(cell.value, CellValue::Empty, "kind 0 without the computed bit is an empty cell");
        assert_eq!(cell.tail_u32s.as_ref(), &[3u32, 9u32][..], "the two slots past the 12-byte header are reported, in order");
    }

    #[test]
    fn error_cells_refuse_by_name_and_report_their_entry() {
        // The error record, byte-identical for `=1/0`, `=SQRT(-1)` and
        // `="a"+1` apart from the entry u32: kind 8, class `00`, flags `02`,
        // entry `05 00 00 00` at offset 12, no value bytes.
        let record: Vec<u8> = [0x05, 0x08, 0, 0, 0, 0, 0, 0, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00].into();
        let err = decode_record(&record, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::ErrorCell { entry: Some(5) }))), "{err:?}");
    }

    #[test]
    fn the_measured_currency_footprints_refuse_as_currency() {
        // usd: kind 10, class `01`/flags `50`, header bytes 6 and 7 = `02 08`.
        let usd: Vec<u8> = [0x05, 0x0a, 0, 0, 0, 0, 0x02, 0x08, 0x01, 0x50, 0x00, 0x00].into();
        let err = decode_record(&usd, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::CurrencyCell { kind: 10, marker: Some((6, 0x02)) }))), "{err:?}");
        // eur: kind 2 again, byte 4 = `02`, an ordinary decimal128 value.
        let mut eur = vec![0x05, 0x02, 0, 0, 0x02, 0, 0, 0, 0x01, 0x30, 0x00, 0x00];
        eur.extend_from_slice(&bid_le(825, 6176 - 2, false));
        eur.extend_from_slice(&[1, 0, 0, 0, 4, 0, 0, 0]);
        let err = decode_record(&eur, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::CurrencyCell { kind: 2, marker: Some((4, 0x02)) }))), "{err:?}");
    }

    #[test]
    fn the_byte_ten_form_refuses_as_unproven_not_as_currency() {
        // gbp and the import-discarded formulas share these bytes: kind 2,
        // class `01`/flags `30`, byte 10 = `10`. No measurement attributes
        // the byte to currency alone, so the refusal names the byte.
        let mut record = vec![0x05, 0x02, 0, 0, 0, 0, 0x01, 0x00, 0x01, 0x30, 0x10, 0x00];
        record.extend_from_slice(&bid_le(12345, 6176 - 1, false));
        record.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        let err = decode_record(&record, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::UnprovenHeaderByte { at: 10, value: 0x10 }))), "{err:?}");
    }

    #[test]
    fn a_date_cell_carrying_the_euro_byte_still_reads_as_a_date() {
        // Five measured date records carry byte 4 = `02` with class `04`
        // flags `90`. They are dates, not currency: the kind-2 gate holds
        // and this cell reads, seconds and all.
        let mut record = vec![0x05, 0x05, 0, 0, 0x02, 0, 0, 0, 0x04, 0x90, 0, 0];
        record.extend_from_slice(&817_344_000.0f64.to_le_bytes());
        record.extend_from_slice(&[3, 0, 0, 0, 3, 0, 0, 0]);
        let cell = decode_record(&record, 0, None).expect("the measured date record reads");
        let CellValue::Date(date) = cell.value else { panic!("a date cell") };
        assert_eq!(date.to_utc().map(|t| t.to_rfc3339()), Some("2026-11-26T00:00:00+00:00".to_string()));
        assert_eq!(&*cell.tail_u32s, &[3, 3]);
    }

    #[test]
    fn a_computed_number_reports_the_entry_after_its_value() {
        // The `=2+3` control: kind 2, flags `32`, the decimal128 for 5, and
        // the entry u32 `3` in the slot a typed record uses for its first
        // tail reference. The refusal reports it and returns no value.
        let mut computed = vec![0x05, 0x02, 0, 0, 0, 0, 0, 0, 0x01, 0x32, 0x00, 0x00];
        computed.extend_from_slice(&bid_le(5, 6176, false));
        computed.extend_from_slice(&[3, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]);
        let err = decode_record(&computed, 0, None).err();
        assert!(matches!(err, Some(Error::Refusal(Refusal::FormulaCell { kind: 2, flag: 0x32, entry: Some(3) }))), "{err:?}");
    }

    #[test]
    fn the_2001_epoch_offset_matches_chrono() {
        // The offset is a constant in the library; chrono is the authority
        // that it names the right instant (AGENTS.md rule 12).
        let epoch =
            chrono::NaiveDate::from_ymd_opt(2001, 1, 1).expect("a real date").and_hms_opt(0, 0, 0).expect("a real time").and_utc().timestamp();
        assert_eq!(epoch, EPOCH_2001_TO_UNIX);
    }

    #[test]
    fn date_seconds_convert_and_refuse_the_unproven() {
        // 2026-11-26 00:00:00 UTC, the fixture's row-1 date (817,344,000 s).
        let d = Date { seconds: 817_344_000.0 };
        assert_eq!(d.to_utc().map(|t| t.to_rfc3339()), Some("2026-11-26T00:00:00+00:00".to_string()));
        // A NaN date is refused at the record gate…
        let record: Vec<u8> =
            [&[0x05, 0x05, 0, 0, 0, 0, 0, 0, 0x04, 0x90, 0, 0][..], &f64::NAN.to_le_bytes(), &[0, 0, 0, 0, 0, 0, 0, 0][..]].concat();
        assert!(matches!(decode_record(&record, 0, None), Err(Error::Refusal(Refusal::SpecialDate { .. }))));
        // …and the public field cannot smuggle one past `to_utc` either:
        // the seconds arrive unvalidated from a hand-built Date.
        assert_eq!(Date { seconds: f64::NAN }.to_utc(), None);
        assert_eq!(Date { seconds: f64::INFINITY }.to_utc(), None);
    }

    #[test]
    fn a_zero_number_keeps_its_sign() {
        assert!(Number { negative: true, coefficient: 0, exponent: 0 }.to_f64().is_sign_negative());
        assert!(Number { negative: false, coefficient: 0, exponent: 0 }.to_f64().is_sign_positive());
    }

    #[test]
    fn a_string_entry_declaring_two_different_texts_refuses() {
        // Set-once applies inside data lists too: entry field 3 stated
        // twice with different text is a contradiction about one string.
        fn varint(mut value: u64) -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return out;
                }
                out.push(byte | 0x80);
            }
        }
        fn vfield(number: u64, value: u64) -> Vec<u8> {
            let mut out = varint(number * 8);
            out.extend(varint(value));
            out
        }
        fn bfield(number: u64, body: &[u8]) -> Vec<u8> {
            let mut out = varint(number * 8 + 2);
            out.extend(varint(body.len() as u64));
            out.extend_from_slice(body);
            out
        }
        let conflicting = bfield(3, &[vfield(1, 0), bfield(3, b"one"), bfield(3, b"two")].concat());
        let err = StringList::parse(700, &conflicting, &mut |_| Ok(()));
        let detail = err.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(detail.contains("field 3 is declared twice with different text values"), "{detail}");
        // The same text stated twice is the same fact twice.
        let repeated = bfield(3, &[vfield(1, 0), bfield(3, b"one"), bfield(3, b"one")].concat());
        let list = StringList::parse(700, &repeated, &mut |_| Ok(())).expect("an identical repeat is not a contradiction");
        assert_eq!(list.get(0).map(|s| &**s), Some("one"));
    }
}
