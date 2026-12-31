//! Runtime values for the DAX evaluator.
//!
//! Scalar values cover the DAX scalar types; tables are column-oriented metadata plus rows of
//! scalars. BLANK is a distinct value, never silently zero or the empty string.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// A DAX scalar value.
///
/// `Currency` and `DateTime` are plain numbers in DAX, so an untagged numeric representation
/// would read them back as `Integer`/`Decimal`. They serialize as tagged JSON objects instead:
/// `{"$currency": 1234}` (scaled by 10,000) and `{"$dateTime": 45292.5}`. Every other variant
/// keeps its natural JSON form, so existing model files and command output stay unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    /// BLANK. It serializes as `null` and is the first untagged match.
    Blank,
    Boolean(bool),
    Integer(i64),
    /// Currency is an integer scaled by 10,000.
    #[serde(with = "currency_serde")]
    Currency(i64),
    /// A decimal. A finite value is a JSON number; `NaN`/`Infinity` become `{"$decimal": "NaN"}`
    /// so they survive a round trip (`serde_json` writes a non-finite float as `null`, which would
    /// read back as BLANK).
    #[serde(with = "decimal_serde")]
    Decimal(f64),
    /// DateTime is an OLE Automation serial: whole days since 1899-12-30 plus a time fraction.
    #[serde(with = "datetime_serde")]
    DateTime(f64),
    String(String),
}

mod currency_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct Tagged {
        #[serde(rename = "$currency")]
        value: i64,
    }

    pub fn serialize<S: Serializer>(value: &i64, serializer: S) -> Result<S::Ok, S::Error> {
        Tagged { value: *value }.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
        Ok(Tagged::deserialize(deserializer)?.value)
    }
}

mod decimals {
    /// The JSON text of a non-finite value, or `None` when it is finite.
    pub fn to_text(value: f64) -> Option<&'static str> {
        if value.is_nan() {
            Some("NaN")
        } else if value == f64::INFINITY {
            Some("Infinity")
        } else if value == f64::NEG_INFINITY {
            Some("-Infinity")
        } else {
            None
        }
    }

    /// The value of a JSON text produced by [`to_text`].
    pub fn from_text(text: &str) -> Option<f64> {
        match text {
            "NaN" => Some(f64::NAN),
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            _ => None,
        }
    }
}

mod decimal_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::decimals;

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Json {
        Number(f64),
        Tagged {
            #[serde(rename = "$decimal")]
            text: String,
        },
    }

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        match decimals::to_text(*value) {
            Some(text) => Json::Tagged { text: text.to_string() }.serialize(serializer),
            None => Json::Number(*value).serialize(serializer),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        match Json::deserialize(deserializer)? {
            Json::Number(value) => Ok(value),
            Json::Tagged { text } => decimals::from_text(&text).ok_or_else(|| serde::de::Error::custom("unknown non-finite decimal")),
        }
    }
}

mod datetime_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::decimals;

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Number {
        Finite(f64),
        Text(String),
    }

    #[derive(Serialize, Deserialize)]
    struct Tagged {
        #[serde(rename = "$dateTime")]
        value: Number,
    }

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match decimals::to_text(*value) {
            Some(text) => Number::Text(text.to_string()),
            None => Number::Finite(*value),
        };
        Tagged { value }.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        match Tagged::deserialize(deserializer)?.value {
            Number::Finite(value) => Ok(value),
            Number::Text(text) => decimals::from_text(&text).ok_or_else(|| serde::de::Error::custom("unknown non-finite serial")),
        }
    }
}

impl Scalar {
    pub fn is_blank(&self) -> bool {
        matches!(self, Scalar::Blank)
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Scalar::Blank => "BLANK",
            Scalar::Boolean(_) => "Boolean",
            Scalar::Integer(_) => "Integer",
            Scalar::Currency(_) => "Currency",
            Scalar::Decimal(_) => "Decimal",
            Scalar::DateTime(_) => "DateTime",
            Scalar::String(_) => "String",
        }
    }

    /// Whether the value is one of the four numeric variants, without coercing anything else.
    pub fn is_numeric(&self) -> bool {
        matches!(self, Scalar::Integer(_) | Scalar::Currency(_) | Scalar::Decimal(_) | Scalar::DateTime(_))
    }

    /// DAX arithmetic coercion: BLANK is 0, booleans are 1/0, numeric text parses, dates are
    /// serials, and currency is divided by 10,000.
    pub fn to_number(&self) -> Option<f64> {
        match self {
            Scalar::Blank => Some(0.0),
            Scalar::Boolean(value) => Some(if *value { 1.0 } else { 0.0 }),
            Scalar::Integer(value) => Some(*value as f64),
            // The major units are rounded once from the exact ratio, like every other Currency
            // conversion: `cents as f64 / 10_000.0` double-rounds a large amount, so a formula
            // would not see the same value the column conversion stores.
            Scalar::Currency(value) => Some(currency_major_of_cents(*value)),
            Scalar::Decimal(value) | Scalar::DateTime(value) => Some(*value),
            // `f64::from_str` accepts "nan"/"inf"; DAX has no text form for those, so they are
            // not numbers here.
            Scalar::String(value) => value.trim().parse::<f64>().ok().filter(|number| number.is_finite()),
        }
    }

    /// DAX's implicit text conversion, used by `&` and the text functions: a whole-valued number
    /// prints without a decimal point (`10`, not `10.0`) and a date prints as its calendar text.
    /// [`Scalar::to_text`] stays the storage/debug spelling other callers rely on.
    pub fn to_dax_text(&self) -> String {
        match self {
            Scalar::Decimal(value) if value.is_finite() && value.fract() == 0.0 => {
                // DAX switches to exponent form for very large whole numbers instead of printing
                // every digit.
                if value.abs() >= 1.0e15 {
                    // Excel writes the exponent's sign: `1E+15`, not Rust's `1E15`.
                    let text = format!("{value:E}");
                    match text.split_once('E') {
                        Some((mantissa, exponent)) if !exponent.starts_with('-') => format!("{mantissa}E+{exponent}"),
                        _ => text,
                    }
                } else {
                    format!("{value:.0}")
                }
            }
            Scalar::Currency(value) => {
                // Integer arithmetic keeps every digit of the scaled range (about 19 significant
                // digits); an f64 round trip would lose the low ones.
                let sign = if *value < 0 { "-" } else { "" };
                let magnitude = value.unsigned_abs();
                let (whole, fraction) = (magnitude / 10_000, magnitude % 10_000);
                if fraction == 0 { format!("{sign}{whole}") } else { format!("{sign}{whole}.{}", format!("{fraction:04}").trim_end_matches('0')) }
            }
            Scalar::DateTime(serial) => datetime_text(*serial),
            // DAX prints at most 15 significant digits; Rust's shortest round-trip form can show
            // 17 (`0.30000000000000004`), so fractional decimals are rounded first.
            Scalar::Decimal(value) if value.is_finite() => {
                let rounded: f64 = format!("{value:.14e}").parse().unwrap_or(*value);
                rounded.to_string()
            }
            other => other.to_text(),
        }
    }

    pub fn to_text(&self) -> String {
        match self {
            Scalar::Blank => String::new(),
            Scalar::Boolean(true) => "TRUE".into(),
            Scalar::Boolean(false) => "FALSE".into(),
            Scalar::Integer(value) => value.to_string(),
            Scalar::Currency(value) => format!("{:.4}", currency_major_of_cents(*value)),
            Scalar::Decimal(value) => {
                if value.fract() == 0.0 {
                    format!("{value:.1}")
                } else {
                    value.to_string()
                }
            }
            Scalar::DateTime(value) => value.to_string(),
            Scalar::String(value) => value.clone(),
        }
    }

    pub fn to_bool(&self) -> Option<bool> {
        match self {
            Scalar::Blank => Some(false),
            Scalar::Boolean(value) => Some(*value),
            Scalar::Integer(value) => Some(*value != 0),
            Scalar::Currency(value) => Some(*value != 0),
            Scalar::Decimal(value) => Some(*value != 0.0),
            Scalar::DateTime(value) => Some(*value != 0.0),
            Scalar::String(value) if value.eq_ignore_ascii_case("true") => Some(true),
            Scalar::String(value) if value.eq_ignore_ascii_case("false") => Some(false),
            Scalar::String(_) => None,
        }
    }

    /// Comparison with DAX's blank coercion for `=`/ordering and case-insensitive strings.
    ///
    /// `None` means the types are not comparable: text against a number or a logical, and any
    /// pair with NaN. Text is never coerced to a number here — arithmetic coerces numeric text
    /// (`to_number`), comparison does not — so the caller decides what an incomparable pair means
    /// (the evaluator maps it to FALSE for `=`/ordering and to an error where DAX raises one).
    pub fn compare(&self, other: &Scalar) -> Option<Ordering> {
        match (self, other) {
            (Scalar::Blank, Scalar::Blank) => Some(Ordering::Equal),
            // BLANK converts to the empty string when compared with text, so `BLANK () = ""` is
            // TRUE and `BLANK () <> ""` is FALSE, symmetrically.
            (Scalar::Blank, Scalar::String(b)) => Some(String::new().cmp(&b.to_lowercase())),
            (Scalar::String(a), Scalar::Blank) => Some(a.to_lowercase().cmp(&String::new())),
            (Scalar::String(a), Scalar::String(b)) => Some(a.to_lowercase().cmp(&b.to_lowercase())),
            (Scalar::String(_), _) | (_, Scalar::String(_)) => None,
            (Scalar::Boolean(a), Scalar::Boolean(b)) => Some(a.cmp(b)),
            // Two keys of the same integer variant compare exactly: above 2^53 the `f64` route
            // would report distinct values as equal, and `IN`/`=` must not.
            (Scalar::Integer(a), Scalar::Integer(b)) => Some(a.cmp(b)),
            (Scalar::Currency(a), Scalar::Currency(b)) => Some(a.cmp(b)),
            _ => numeric_compare(self, other),
        }
    }

    /// Identity for relationship joins and member filters: BLANK equals only BLANK and text is
    /// case-sensitive, while the numeric variants compare by value — a key can be `Integer` on one
    /// side and `Decimal` or `Currency` on the other, and the two must still join.
    pub fn strict_eq(&self, other: &Scalar) -> bool {
        match (self, other) {
            (Scalar::Blank, Scalar::Blank) => true,
            (Scalar::String(a), Scalar::String(b)) => a == b,
            (a, b) if a.is_numeric() && b.is_numeric() => {
                // Two keys of the same variant compare exactly, however large they are.
                if std::mem::discriminant(a) == std::mem::discriminant(b) {
                    return a == b;
                }
                match (exact_number(a), exact_number(b)) {
                    (Some(x), Some(y)) => x == y,
                    _ => false,
                }
            }
            _ => self == other,
        }
    }
}

/// A comparable/hashable key used for filter context values, relationship joins and dictionary
/// lookups.
///
/// Keys keep the exact spelling: they double as the reported key in integrity findings. Where DAX
/// compares values for *distinctness* instead of identity — `DISTINCTCOUNT`, `VALUES`/`DISTINCT`
/// — the text folds through [`distinct_key`], which is the model's case-insensitive collation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScalarKey {
    Blank,
    Boolean(bool),
    Integer(i64),
    Currency(i64),
    Decimal(u64),
    DateTime(u64),
    String(String),
}

impl From<&Scalar> for ScalarKey {
    fn from(value: &Scalar) -> Self {
        match value {
            Scalar::Blank => ScalarKey::Blank,
            Scalar::Boolean(value) => ScalarKey::Boolean(*value),
            Scalar::Integer(value) => ScalarKey::Integer(*value),
            Scalar::Currency(value) => ScalarKey::Currency(*value),
            Scalar::Decimal(value) => ScalarKey::Decimal(order_bits(*value)),
            Scalar::DateTime(value) => ScalarKey::DateTime(order_bits(*value)),
            Scalar::String(value) => ScalarKey::String(value.clone()),
        }
    }
}

/// The exact numeric value of a scalar: integers, Currency amounts, blanks and booleans are
/// exact rationals (Currency is scaled by 10,000); Decimal and DateTime are `f64`s.
enum Number {
    Rational { numerator: i128, denominator: u32 },
    Float(f64),
}

fn number(value: &Scalar) -> Option<Number> {
    match value {
        Scalar::Blank => Some(Number::Rational { numerator: 0, denominator: 1 }),
        Scalar::Boolean(flag) => Some(Number::Rational { numerator: i128::from(*flag), denominator: 1 }),
        Scalar::Integer(number) => Some(Number::Rational { numerator: i128::from(*number), denominator: 1 }),
        Scalar::Currency(number) => Some(Number::Rational { numerator: i128::from(*number), denominator: 10_000 }),
        Scalar::Decimal(number) | Scalar::DateTime(number) => Some(Number::Float(*number)),
        Scalar::String(_) => None,
    }
}

/// Compares `a` with `b * 2^exponent` exactly, for positive `a` and `b`.
fn compare_with_power_of_two(a: u128, b: u128, exponent: i32) -> Ordering {
    let bits = |value: u128| (u128::BITS - value.leading_zeros()) as i32;
    if exponent >= 0 {
        let (left_bits, right_bits) = (bits(a), bits(b) + exponent);
        if left_bits != right_bits {
            return left_bits.cmp(&right_bits);
        }
        a.cmp(&(b << exponent as u32))
    } else {
        let shift = exponent.unsigned_abs();
        let (left_bits, right_bits) = (bits(a) + shift as i32, bits(b));
        if left_bits != right_bits {
            return left_bits.cmp(&right_bits);
        }
        (a << shift).cmp(&b)
    }
}

/// Compares the exact rational `numerator / denominator` with an `f64` without rounding either
/// side through `f64`: a Currency amount past 2^53 must not compare equal to a Decimal it
/// differs from. `None` only for NaN (the two values are unordered in DAX).
fn compare_rational_f64(numerator: i128, denominator: u32, value: f64) -> Option<Ordering> {
    if value.is_nan() {
        return None;
    }
    if value == f64::INFINITY {
        return Some(Ordering::Less);
    }
    if value == f64::NEG_INFINITY {
        return Some(Ordering::Greater);
    }
    if value == 0.0 {
        return Some(numerator.cmp(&0));
    }
    if numerator == 0 {
        return Some(if value.is_sign_negative() { Ordering::Greater } else { Ordering::Less });
    }
    let value_negative = value.is_sign_negative();
    let numerator_negative = numerator < 0;
    if numerator_negative != value_negative {
        return Some(if value_negative { Ordering::Greater } else { Ordering::Less });
    }
    // Compare |numerator| / denominator with |value|: |value| = significand * 2^exponent, so
    // |value| * denominator = (significand * denominator) * 2^exponent exactly.
    let bits = value.abs().to_bits();
    let exponent_field = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1_u64 << 52) - 1);
    let (significand, exponent) = if exponent_field == 0 { (fraction, -1074) } else { ((1_u64 << 52) | fraction, exponent_field - 1023 - 52) };
    let scaled = u128::from(significand) * u128::from(denominator);
    let ordering = compare_with_power_of_two(numerator.unsigned_abs(), scaled, exponent);
    Some(if value_negative { ordering.reverse() } else { ordering })
}

fn compare_numbers(left: &Number, right: &Number) -> Option<Ordering> {
    match (left, right) {
        (Number::Rational { numerator: a, denominator: ad }, Number::Rational { numerator: b, denominator: bd }) => {
            Some((*a * i128::from(*bd)).cmp(&(*b * i128::from(*ad))))
        }
        (Number::Float(a), Number::Float(b)) => a.partial_cmp(b),
        (Number::Rational { numerator, denominator }, Number::Float(value)) => compare_rational_f64(*numerator, *denominator, *value),
        (Number::Float(value), Number::Rational { numerator, denominator }) => {
            compare_rational_f64(*numerator, *denominator, *value).map(Ordering::reverse)
        }
    }
}

/// Compares two numeric scalars with DAX's formula coercion.
///
/// `Integer` and `Currency` pairs compare at Currency's 1/10,000 unit through `i128`, so values
/// above 2^53 are not rounded into their neighbour; an `Integer` against an integral
/// `Decimal`/`DateTime` compares through `i128` too. Every other pair coerces through `f64` as
/// DAX's conversion table specifies (a `Currency` against a REAL compares as REAL, so `0.1000`
/// matches the REAL literal `0.1`). `None` when a NaN is involved or a side is not numeric. This is
/// the evaluator's formula comparison; the exact, transitive order sorting uses is
/// [`total_numeric_cmp`].
fn numeric_compare(left: &Scalar, right: &Scalar) -> Option<Ordering> {
    fn exact(value: &Scalar) -> Option<i128> {
        match value {
            Scalar::Integer(number) => Some(i128::from(*number)),
            Scalar::Decimal(number) | Scalar::DateTime(number) if number.fract() == 0.0 && number.abs() < 9.2e18 => Some(*number as i128),
            _ => None,
        }
    }
    fn currency_scaled(value: &Scalar) -> Option<i128> {
        match value {
            Scalar::Integer(number) => Some(i128::from(*number) * 10_000),
            Scalar::Currency(number) => Some(i128::from(*number)),
            _ => None,
        }
    }
    if let (Some(a), Some(b)) = (currency_scaled(left), currency_scaled(right)) {
        return Some(a.cmp(&b));
    }
    let integer_involved = matches!(left, Scalar::Integer(_) | Scalar::Currency(_)) || matches!(right, Scalar::Integer(_) | Scalar::Currency(_));
    if integer_involved && let (Some(a), Some(b)) = (exact(left), exact(right)) {
        return Some(a.cmp(&b));
    }
    left.to_number()?.partial_cmp(&right.to_number()?)
}

/// A total numeric order for sorting (`sort_cmp`): numeric variants compare by exact value without
/// rounding through an `f64` (a Currency amount above 2^53 does not collapse onto its neighbour),
/// and NaN sorts after every other number (all NaNs equal), so the relation is transitive for
/// every pair of numeric keys, finite or not.
fn total_numeric_cmp(left: &Scalar, right: &Scalar) -> Ordering {
    let (Some(a), Some(b)) = (number(left), number(right)) else { return Ordering::Equal };
    let nan = |number: &Number| matches!(number, Number::Float(value) if value.is_nan());
    match (nan(&a), nan(&b)) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => compare_numbers(&a, &b).unwrap_or(Ordering::Equal),
    }
}

/// [`relationship_key_of`] for a value: the key a relationship index stores for it under the
/// numeric rule.
pub(crate) fn relationship_key_of_value(value: &Scalar) -> ScalarKey {
    relationship_key_of(&ScalarKey::from(value))
}

/// The stored cents a major-unit `f64` round-trips to, computed without rounding through `f64`.
///
/// `major * 10_000.0` in `f64` loses the last digit at large magnitudes:
/// `900719925474099.0 * 10_000.0` is `9007199254740989952`, not the exact product
/// `9007199254740990000`, so a round trip through that multiplication accepts a major unit that
/// is not the stored amount. Scaling the float's significand exactly and rounding to the nearest
/// integer gives the one stored amount the fold may use; small fractional amounts such as
/// `Currency(199_900)` (19.99) still round back to their own cents.
fn currency_cents_of_major(major: f64) -> Option<i64> {
    if !major.is_finite() {
        return None;
    }
    if major == 0.0 {
        return Some(0);
    }
    let bits = major.abs().to_bits();
    let exponent_field = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1_u64 << 52) - 1);
    let (significand, exponent) = if exponent_field == 0 { (fraction, -1074) } else { ((1_u64 << 52) | fraction, exponent_field - 1023 - 52) };
    let scaled = u128::from(significand) * 10_000;
    let magnitude = match u32::try_from(exponent) {
        Ok(shift) => scaled.checked_shl(shift).filter(|shifted| shifted >> shift == scaled)?,
        Err(_) => {
            let shift = exponent.unsigned_abs();
            if shift >= 128 {
                return None;
            }
            let half = 1_u128 << (shift - 1);
            (scaled + half) >> shift
        }
    };
    let cents = i64::try_from(magnitude).ok()?;
    Some(if major.is_sign_negative() { -cents } else { cents })
}

/// The major-unit float of a stored cents amount, rounded once from the exact ratio.
///
/// `cents as f64 / 10_000.0` rounds the cents to a float before dividing, which double-rounds
/// large amounts: `144_115_188_075_870_000` cents is exactly `14_411_518_807_587` major units,
/// but the cast loses precision and the division gives `14_411_518_807_587.002`. Rounding the
/// exact integer ratio `cents / 10_000` to the nearest float (ties to even) keeps the value
/// exact in both [`relationship_key_of`] and [`exact_number`], and it is the conversion every
/// caller that turns a `Scalar::Currency` into major units should use.
pub fn currency_major_of_cents(cents: i64) -> f64 {
    if cents == 0 {
        return 0.0;
    }
    let negative = cents < 0;
    let magnitude = u128::from(cents.unsigned_abs());
    const DENOM: u128 = 10_000;
    // The largest `b` with `DENOM * 2^b <= magnitude`: the ratio lies in [2^b, 2^(b+1)).
    let ratio_at_least = |b: i32| -> bool { if b >= 0 { (DENOM << b as u32) <= magnitude } else { DENOM <= (magnitude << (-b as u32)) } };
    let bits = 128 - magnitude.leading_zeros() as i32;
    let mut b = bits - 14;
    while ratio_at_least(b + 1) {
        b += 1;
    }
    while !ratio_at_least(b) {
        b -= 1;
    }
    // Scale the ratio so its significand is a 53-bit integer, then round it to nearest even.
    let shift = 52 - b;
    let numerator = magnitude << shift as u32;
    let mut significand = numerator / DENOM;
    let remainder = numerator % DENOM;
    if remainder * 2 > DENOM || (remainder * 2 == DENOM && significand & 1 == 1) {
        significand += 1;
    }
    if significand == 1_u128 << 53 {
        significand >>= 1;
        b += 1;
    }
    let exponent = (b + 1023) as u64;
    let fraction = (significand - (1_u128 << 52)) as u64;
    let sign = if negative { 1_u64 << 63 } else { 0 };
    f64::from_bits(sign | exponent << 52 | fraction)
}

/// [`relationship_key`] for a key that is already normalized-except-for-variant.
pub(crate) fn relationship_key_of(key: &ScalarKey) -> ScalarKey {
    match key {
        ScalarKey::Integer(number) => {
            // An integer that a float holds exactly joins the same key as the equal decimal; the
            // `i128` round trip rejects the saturating `i64` casts at the bounds (i64::MAX).
            let as_float = *number as f64;
            if as_float as i128 == i128::from(*number) { ScalarKey::Decimal(order_bits(as_float)) } else { key.clone() }
        }
        ScalarKey::Currency(number) => {
            let major = currency_major_of_cents(*number);
            // The major unit folds onto the Decimal key only when scaling it back by 10,000
            // recovers the stored amount exactly: `Currency(9007199254740989952)`
            // (900719925474098.9952) would otherwise join `Decimal(900719925474099.0)` although
            // the two differ by 0.0048. An exactly representable fraction such as
            // `Currency(10_000_000_000_005_000)` (1_000_000_000_000.5) still folds.
            if currency_cents_of_major(major) == Some(*number) { ScalarKey::Decimal(order_bits(major)) } else { key.clone() }
        }
        // A NaN serial has no ordering and never joins, so it keeps its own variant instead of
        // folding onto a `Decimal` NaN with the same bits.
        ScalarKey::DateTime(serial) if !bits_order(*serial).is_nan() => ScalarKey::Decimal(*serial),
        other => other.clone(),
    }
}

/// Intersects two key sets under [`folded_key`], keeping the left-hand representatives.
///
/// Two filters that allow `"East"` and `"east"` accept the same rows, so their intersection must
/// not be empty; the same holds for `Integer(2)` and `Decimal(2.0)`.
pub(crate) fn fold_intersect(left: &BTreeSet<ScalarKey>, right: &BTreeSet<ScalarKey>) -> BTreeSet<ScalarKey> {
    let right: BTreeSet<ScalarKey> = right.iter().map(folded_key).collect();
    left.iter().filter(|key| right.contains(&folded_key(key))).cloned().collect()
}

/// Whether a key holds a NaN value, which never joins and is never a relationship key.
pub(crate) fn is_nan_key(key: &ScalarKey) -> bool {
    match key {
        ScalarKey::Decimal(bits) | ScalarKey::DateTime(bits) => bits_order(*bits).is_nan(),
        _ => false,
    }
}

/// The same key with text folded to lower case: the rule filter keys and the values they are
/// compared with share, so a filter set from `VALUES` matches every spelling of the value.
pub(crate) fn folded_key(key: &ScalarKey) -> ScalarKey {
    match key {
        ScalarKey::String(text) => ScalarKey::String(text.to_lowercase()),
        // Numbers fold to one variant too, so a filter key built from `Integer(3)` matches a
        // column cell stored as `Decimal(3.0)` (a promoted column) and vice versa.
        other => relationship_key_of(other),
    }
}

/// The key a distinctness comparison uses: text folds to lower case, the model collation, so `"A"`
/// and `"a"` are one value. Every other type keeps its exact key.
///
/// `DISTINCTCOUNT`, `DISTINCTCOUNTNOBLANK`, `VALUES`/`DISTINCT` and the storage dictionary all use
/// this, so a faithful model and a row-scanned one count the same values.
pub(crate) fn distinct_key(value: &Scalar) -> ScalarKey {
    // Text folds by case and numbers fold by value: a promoted column can hold `Integer(2)` and
    // `Decimal(2.0)` in the same cell family, and DAX counts that as one value. The relationship
    // rule keeps the conversions exact (and NaN distinct).
    folded_key(&ScalarKey::from(value))
}

/// The numeric value of a variant that an `f64` holds exactly.
///
/// An `Integer` folds through `f64` only when the conversion round-trips exactly: beyond 2^53
/// `9007199254740992` and `9007199254740993` share an `f64`, and a relationship must not treat
/// two distinct keys as the same one; `i64::MAX` converts to 2^63 and must not fold onto it. A
/// `Currency` folds only when scaling its major unit back by 10,000 recovers the stored cents
/// exactly, so a rounded neighbour (`Currency(9007199254740989952)` against
/// `Decimal(900719925474099.0)`) stays distinct while an exactly representable fraction still
/// joins. The rule is the same one [`relationship_key_of`] applies, so `strict_eq` and the join
/// indexes agree.
fn exact_number(value: &Scalar) -> Option<f64> {
    match value {
        Scalar::Integer(number) => {
            let as_float = *number as f64;
            if as_float as i128 == i128::from(*number) { Some(as_float) } else { None }
        }
        Scalar::Currency(number) => {
            let major = currency_major_of_cents(*number);
            if currency_cents_of_major(major) == Some(*number) { Some(major) } else { None }
        }
        Scalar::Decimal(number) | Scalar::DateTime(number) => Some(*number),
        _ => None,
    }
}

/// Maps an `f64` to a `u64` whose unsigned order matches numeric order. `-0.0` and `0.0` map to
/// the same key, so `Ord` on [`ScalarKey`] sorts pivot groups numerically.
fn order_bits(value: f64) -> u64 {
    let value = if value == 0.0 { 0.0 } else { value };
    let bits = value.to_bits();
    if bits >> 63 == 1 { !bits } else { bits | (1 << 63) }
}

/// Inverse of [`order_bits`].
pub(crate) fn bits_order(bits: u64) -> f64 {
    let bits = if bits >> 63 == 1 { bits & !(1 << 63) } else { !bits };
    f64::from_bits(bits)
}

impl ScalarKey {
    /// Rebuilds the scalar that produced this key.
    pub fn to_scalar(&self) -> Scalar {
        match self {
            ScalarKey::Blank => Scalar::Blank,
            ScalarKey::Boolean(value) => Scalar::Boolean(*value),
            ScalarKey::Integer(value) => Scalar::Integer(*value),
            ScalarKey::Currency(value) => Scalar::Currency(*value),
            ScalarKey::Decimal(value) => Scalar::Decimal(bits_order(*value)),
            ScalarKey::DateTime(value) => Scalar::DateTime(bits_order(*value)),
            ScalarKey::String(value) => Scalar::String(value.clone()),
        }
    }

    /// The key a relationship join normalizes this key to: an Integer, Currency amount or
    /// DateTime serial that holds exactly as a decimal folds onto the Decimal key, so an
    /// Integer 2 joins a Decimal 2.0. Relationship indexes store and look up this key.
    pub fn relationship(&self) -> ScalarKey {
        relationship_key_of(self)
    }

    /// Data View sort order. Numeric variants (`Integer`, `Currency`, `Decimal`, `DateTime`)
    /// compare by exact numeric value across variants, so `Integer(2)` and `Decimal(1.5)` order
    /// 1.5 then 2, equal numbers compare `Equal` (a stable sort keeps their stored order), and
    /// non-finite values have a consistent place (-∞ < finite < +∞ < NaN); every other pair
    /// keeps [`ScalarKey`]'s variant order.
    pub fn sort_cmp(&self, other: &ScalarKey) -> Ordering {
        let numeric =
            |key: &ScalarKey| matches!(key, ScalarKey::Integer(_) | ScalarKey::Currency(_) | ScalarKey::Decimal(_) | ScalarKey::DateTime(_));
        if numeric(self) && numeric(other) {
            return total_numeric_cmp(&self.to_scalar(), &other.to_scalar());
        }
        self.cmp(other)
    }
}

/// A `DateTime` serial as DAX prints it: `M/D/YYYY H:MM:SS AM/PM`.
fn datetime_text(serial: f64) -> String {
    use chrono::Datelike;

    // A non-finite serial is not a date: print the value itself instead of a fabricated one
    // (`NaN.floor() as i64` is 0, which would render as 1899-12-30 noon).
    if !serial.is_finite() {
        return serial.to_string();
    }
    let epoch = chrono::NaiveDate::from_ymd_opt(1899, 12, 30);
    let Some(epoch) = epoch else { return serial.to_string() };
    let mut seconds = ((serial - serial.floor()) * 86_400.0).round() as i64;
    let mut days = serial.floor() as i64;
    if seconds >= 86_400 {
        seconds -= 86_400;
        days = days.saturating_add(1);
    }
    let Some(date) = chrono::Duration::try_days(days).and_then(|offset| epoch.checked_add_signed(offset)) else {
        return serial.to_string();
    };
    let (hour, minute, second) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    let hour12 = if hour % 12 == 0 { 12 } else { hour % 12 };
    let meridiem = if hour < 12 { "AM" } else { "PM" };
    format!("{}/{}/{} {}:{minute:02}:{second:02} {meridiem}", date.month(), date.day(), date.year(), hour12)
}

/// A calendar date and time in the DAX date system: the real Gregorian calendar counted from
/// 1899-12-30 (day 0), without Excel's 1900 leap-year compatibility day. Serial 60 is 1900-02-28.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DaxDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub milli: u32,
}

/// The last valid day serial in the DAX calendar (9999-12-31).
const DAX_MAX_DAY: i64 = 2_958_465;

/// Decodes a DAX date serial into the real Gregorian calendar (`1899-12-30` is day 0, so serial
/// 60 is 1900-02-28). `None` for a non-finite serial or one outside 1899-12-30..=9999-12-31.
pub fn dax_datetime(serial: f64) -> Option<DaxDateTime> {
    if !serial.is_finite() || !(0.0..(DAX_MAX_DAY as f64 + 1.0)).contains(&serial) {
        return None;
    }
    let mut days = serial.floor() as i64;
    let mut millis = ((serial - serial.floor()) * 86_400_000.0).round() as i64;
    if millis >= 86_400_000 {
        millis -= 86_400_000;
        days += 1;
    }
    if !(0..=DAX_MAX_DAY).contains(&days) {
        return None;
    }
    let epoch = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?;
    let date = epoch.checked_add_signed(chrono::Duration::try_days(days)?)?;
    use chrono::Datelike;
    Some(DaxDateTime {
        year: date.year(),
        month: date.month(),
        day: date.day(),
        hour: (millis / 3_600_000) as u32,
        minute: ((millis / 60_000) % 60) as u32,
        second: ((millis / 1_000) % 60) as u32,
        milli: (millis % 1_000) as u32,
    })
}

/// The DAX date serial of a real Gregorian calendar date (`1899-12-30` is day 0; 1900-02-28 is
/// serial 60, and 1900-02-29 does not exist). `None` for an impossible date or one outside the
/// supported serial range.
pub fn dax_serial_from_ymd(year: i64, month: i64, day: i64) -> Option<f64> {
    let (year, month, day) = (i32::try_from(year).ok()?, u32::try_from(month).ok()?, u32::try_from(day).ok()?);
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    let epoch = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?;
    let days = date.signed_duration_since(epoch).num_days();
    (0..=DAX_MAX_DAY).contains(&days).then_some(days as f64)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableColumn {
    pub name: String,
}

/// A materialized table value.
#[derive(Clone, Debug, PartialEq)]
pub struct TableValue {
    pub columns: Vec<TableColumn>,
    pub rows: Vec<Vec<Scalar>>,
    /// The model table this value came from, when known. It lets row-context evaluation avoid
    /// guessing from column names.
    pub lineage: Option<usize>,
}

impl TableValue {
    pub fn new(columns: Vec<TableColumn>, rows: Vec<Vec<Scalar>>) -> Self {
        TableValue { columns, rows, lineage: None }
    }

    pub fn with_lineage(mut self, lineage: usize) -> Self {
        self.lineage = Some(lineage);
        self
    }

    /// Keeps the existing lineage when the input had one.
    pub fn with_lineage_if(mut self, lineage: Option<usize>) -> Self {
        self.lineage = lineage;
        self
    }

    /// Builds a table from rows whose column names are given.
    pub fn from_rows(columns: Vec<TableColumn>, rows: Vec<Vec<Scalar>>, lineage: Option<usize>) -> Self {
        TableValue { columns, rows, lineage }
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|column| column.name.eq_ignore_ascii_case(name))
    }

    pub fn column(&self, index: usize) -> Vec<Scalar> {
        self.rows.iter().filter_map(|row| row.get(index).cloned()).collect()
    }

    pub fn distinct_rows(&self) -> Self {
        let mut seen = BTreeSet::new();
        let mut rows = Vec::new();
        for row in &self.rows {
            let key: Vec<ScalarKey> = row.iter().map(distinct_key).collect();
            if seen.insert(key) {
                rows.push(row.clone());
            }
        }
        TableValue { columns: self.columns.clone(), rows, lineage: self.lineage }
    }
}

/// A runtime evaluation error.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct EvalError {
    pub message: String,
}

impl EvalError {
    pub fn new(message: impl Into<String>) -> Self {
        EvalError { message: message.into() }
    }

    pub fn not_implemented(name: &str) -> Self {
        EvalError::new(format!("DAX function `{name}` is not implemented by this evaluator"))
    }
}

#[cfg(test)]
mod tests {

    /// A fractional currency amount joins the same key as the equal decimal.
    #[test]
    fn a_fractional_currency_joins_an_equal_decimal() {
        assert_eq!(relationship_key_of_value(&Scalar::Currency(5_000)), relationship_key_of_value(&Scalar::Decimal(0.5)));
        assert_eq!(relationship_key_of_value(&Scalar::Currency(199_900)), relationship_key_of_value(&Scalar::Decimal(19.99)));
    }

    /// A Currency coerces to its major units with one rounding step, so a formula sees the same
    /// value the column conversion stores.
    #[test]
    fn a_currency_coerces_to_its_exact_major_units() {
        let currency = Scalar::Currency(144_115_188_075_870_000);
        assert_eq!(currency.to_number(), Some(14_411_518_807_587.0), "the major units keep every digit");
        assert_eq!(currency.to_text(), "14411518807587.0000", "the text spells the same value");
        assert_eq!(Scalar::Currency(10_123).to_number(), Some(1.0123));
    }

    /// A Currency folds onto a Decimal only when its major unit is exactly the stored amount: a
    /// value that merely rounds onto its neighbour keeps its own key, while an exactly
    /// representable fraction above 2^53 still joins.
    #[test]
    fn a_currency_folds_onto_a_decimal_only_when_the_major_unit_is_exact() {
        // 9007199254740989952 cents is 900719925474098.9952, whose float major unit rounds to
        // 900719925474099.0: it must not join that Decimal or the equal Integer.
        let currency = Scalar::Currency(9_007_199_254_740_989_952);
        let neighbour = Scalar::Decimal(900_719_925_474_099.0);
        let integer = Scalar::Integer(900_719_925_474_099);
        assert_eq!(relationship_key_of_value(&currency), ScalarKey::from(&currency));
        assert_ne!(relationship_key_of_value(&currency), relationship_key_of_value(&neighbour));
        assert_ne!(relationship_key_of_value(&currency), relationship_key_of_value(&integer));
        assert!(!currency.strict_eq(&neighbour));
        assert!(!currency.strict_eq(&integer));
        // 10_000_000_000_005_000 cents is exactly 1_000_000_000_000.5, a float Decimal, so the
        // key and strict_eq still fold it above 2^53.
        let fractional = Scalar::Currency(10_000_000_000_005_000);
        let decimal = Scalar::Decimal(1_000_000_000_000.5);
        assert_eq!(relationship_key_of_value(&fractional), relationship_key_of_value(&decimal));
        assert!(fractional.strict_eq(&decimal));
        assert!(!fractional.strict_eq(&Scalar::Decimal(1_000_000_000_000.25)));
        // An exact whole major unit above 2^53 joins its Decimal and its Integer.
        let whole = Scalar::Currency(9_007_199_254_740_990_000);
        assert_eq!(relationship_key_of_value(&whole), relationship_key_of_value(&neighbour));
        assert!(whole.strict_eq(&neighbour));
        assert!(whole.strict_eq(&integer));
        // A stored amount whose major unit divides exactly is not rounded through an intermediate
        // float: 144_115_188_075_870_000 cents is exactly 14_411_518_807_587 major units.
        let large_exact = Scalar::Currency(144_115_188_075_870_000);
        let large_decimal = Scalar::Decimal(14_411_518_807_587.0);
        let large_integer = Scalar::Integer(14_411_518_807_587);
        assert_eq!(relationship_key_of_value(&large_exact), relationship_key_of_value(&large_decimal));
        assert_eq!(relationship_key_of_value(&large_exact), relationship_key_of_value(&large_integer));
        assert!(large_exact.strict_eq(&large_decimal));
        assert!(large_exact.strict_eq(&large_integer));
        // A neighbour that only rounds onto that major unit keeps its own key.
        let large_neighbour = Scalar::Currency(144_115_188_075_870_001);
        assert_eq!(relationship_key_of_value(&large_neighbour), ScalarKey::from(&large_neighbour));
        assert_ne!(relationship_key_of_value(&large_neighbour), relationship_key_of_value(&large_decimal));
        assert!(!large_neighbour.strict_eq(&large_decimal));
        // A smaller fractional amount still folds, and NaN stays unequal.
        assert_eq!(relationship_key_of_value(&Scalar::Currency(5_000)), relationship_key_of_value(&Scalar::Decimal(0.5)));
        assert!(Scalar::Currency(5_000).strict_eq(&Scalar::Decimal(0.5)));
        assert!(!Scalar::Currency(5_000).strict_eq(&Scalar::Decimal(f64::NAN)));
        // i64::MAX casts to the float 2^63; the saturating round trip must not fold it onto it.
        let max = Scalar::Integer(i64::MAX);
        assert_eq!(relationship_key_of_value(&max), ScalarKey::from(&max));
        assert_ne!(relationship_key_of_value(&max), relationship_key_of_value(&Scalar::Decimal(9_223_372_036_854_775_808.0)));
        assert!(!max.strict_eq(&Scalar::Decimal(9_223_372_036_854_775_808.0)));
        // Integers above 2^53 fold when exact and stay distinct when they share a float.
        let exact_large = Scalar::Integer(18_014_398_509_481_984);
        assert_eq!(relationship_key_of_value(&exact_large), relationship_key_of_value(&Scalar::Decimal(18_014_398_509_481_984.0)));
        assert!(exact_large.strict_eq(&Scalar::Decimal(18_014_398_509_481_984.0)));
        let inexact = Scalar::Integer(9_007_199_254_740_993);
        assert_ne!(relationship_key_of_value(&inexact), relationship_key_of_value(&Scalar::Decimal(9_007_199_254_740_992.0)));
        assert!(!inexact.strict_eq(&Scalar::Decimal(9_007_199_254_740_992.0)));
    }
    use super::*;

    #[test]
    fn distinct_keys_treat_one_number_as_one_value() {
        assert_eq!(distinct_key(&Scalar::Integer(2)), distinct_key(&Scalar::Decimal(2.0)));
        assert_eq!(distinct_key(&Scalar::Currency(20_000)), distinct_key(&Scalar::Decimal(2.0)));
        assert_eq!(distinct_key(&Scalar::String("A".into())), distinct_key(&Scalar::String("a".into())));
        assert_ne!(distinct_key(&Scalar::Integer(2)), distinct_key(&Scalar::Integer(3)));
        // A non-finite serial prints as itself, not as a fabricated calendar date.
        assert_eq!(Scalar::DateTime(f64::NAN).to_dax_text(), "NaN");
    }

    #[test]
    fn non_finite_values_survive_a_json_round_trip() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for scalar in [Scalar::Decimal(value), Scalar::DateTime(value)] {
                let json = serde_json::to_value(&scalar).expect("serialize");
                let back: Scalar = serde_json::from_value(json.clone()).expect("deserialize");
                assert_eq!(format!("{back:?}"), format!("{scalar:?}"), "round trip through {json}");
            }
        }
        // A finite decimal keeps its natural JSON number, and text is still text.
        assert_eq!(serde_json::to_value(Scalar::Decimal(1.5)).expect("serialize"), serde_json::json!(1.5));
        let text: Scalar = serde_json::from_value(serde_json::json!("NaN")).expect("deserialize");
        assert_eq!(text, Scalar::String("NaN".into()));
    }

    #[test]
    fn dax_calendar_marks_serial_60_as_february_28() {
        let sixty = dax_datetime(60.0).expect("serial 60");
        assert_eq!((sixty.year, sixty.month, sixty.day), (1900, 2, 28));
        assert_eq!(dax_serial_from_ymd(1900, 2, 28), Some(60.0));
        assert_eq!(dax_serial_from_ymd(1900, 2, 29), None, "1900 is not a leap year in the DAX calendar");
        assert_eq!(dax_serial_from_ymd(1900, 1, 1), Some(2.0));
        assert_eq!(dax_serial_from_ymd(2024, 1, 1), Some(45_292.0));
        assert!(dax_datetime(-1.0).is_none(), "serial dates start at 1899-12-30");
        assert!(dax_datetime(2_958_466.0).is_none(), "serial dates end at 9999-12-31");
        assert_eq!(Scalar::DateTime(60.0).to_dax_text(), "2/28/1900 12:00:00 AM");
    }

    #[test]
    fn sort_keys_compare_numeric_variants_by_value() {
        let two = ScalarKey::from(&Scalar::Integer(2));
        let two_point_zero = ScalarKey::from(&Scalar::Decimal(2.0));
        let one_and_half = ScalarKey::from(&Scalar::Decimal(1.5));
        assert_eq!(one_and_half.sort_cmp(&two), Ordering::Less);
        assert_eq!(two.sort_cmp(&two_point_zero), Ordering::Equal);
        assert_eq!(two.sort_cmp(&one_and_half), Ordering::Greater);
        assert_eq!(two.relationship(), two_point_zero.relationship());
    }

    #[test]
    fn sorting_is_exact_and_transitive_while_formula_comparison_follows_dax_coercion() {
        // Currency(10000000000000001) is 1000000000000.0001 major units, strictly greater than
        // Decimal(1e12) and than Currency(10000000000000000), which sort equal. The exact sort
        // order stays transitive (the old f64 route made a == b == c yet a > c).
        let a = Scalar::Currency(10_000_000_000_000_001);
        let b = Scalar::Decimal(1_000_000_000_000.0);
        let c = Scalar::Currency(10_000_000_000_000_000);
        let keys = [ScalarKey::from(&a), ScalarKey::from(&b), ScalarKey::from(&c)];
        assert_eq!(keys[0].sort_cmp(&keys[1]), Ordering::Greater);
        assert_eq!(keys[1].sort_cmp(&keys[2]), Ordering::Equal);
        assert_eq!(keys[0].sort_cmp(&keys[2]), Ordering::Greater);
        // Formula comparisons coerce Currency against a REAL (Decimal/DateTime) to REAL as DAX
        // specifies, so a Currency amount of 0.1000 matches the REAL literal 0.1.
        assert_eq!(Scalar::Currency(1_000).compare(&Scalar::Decimal(0.1)), Some(Ordering::Equal));
        // The coercion rounds the major units once, so a Currency of 1_000_000_000_000.0001 major
        // units stays above the REAL literal 1e12 (casting the scaled cents to an f64 first lost
        // the low digit and compared the two equal).
        assert_eq!(a.compare(&b), Some(Ordering::Greater));
        assert_eq!(b.compare(&c), Some(Ordering::Equal));
        assert_eq!(a.compare(&c), Some(Ordering::Greater), "Currency against Currency stays exact");
        // An Integer and a Decimal above 2^53 stay exact through the integral path.
        assert_eq!(Scalar::Integer(9_007_199_254_740_993).compare(&Scalar::Decimal(9_007_199_254_740_992.0)), Some(Ordering::Greater));
        // Negative Currency against Decimal keeps the sign order.
        assert_eq!(Scalar::Currency(-10_000).compare(&Scalar::Decimal(0.5)), Some(Ordering::Less));
        assert_eq!(Scalar::Currency(-15_000).compare(&Scalar::Decimal(-2.0)), Some(Ordering::Greater));
    }

    #[test]
    fn integer_and_currency_comparisons_keep_the_last_currency_digit() {
        // 900719925475 major units against 900719925475.0001: through f64 both round to the same
        // value, so the pair must compare at Currency's stored scale.
        let integer = Scalar::Integer(900_719_925_475);
        let currency = Scalar::Currency(9_007_199_254_750_001);
        assert_eq!(integer.compare(&currency), Some(Ordering::Less));
        assert_eq!(currency.compare(&integer), Some(Ordering::Greater));
        assert_eq!(Scalar::Integer(1).compare(&Scalar::Currency(10_000)), Some(Ordering::Equal));
        assert_eq!(Scalar::Integer(-1).compare(&Scalar::Currency(-10_000)), Some(Ordering::Equal));

        // Two Currency values one hundredth apart past 2^53 stay distinct.
        let lower = Scalar::Currency(9_007_199_254_750_000);
        assert_eq!(lower.compare(&currency), Some(Ordering::Less));
        assert_eq!(currency.compare(&lower), Some(Ordering::Greater));

        // Currency against a REAL still follows DAX's REAL coercion; Integer against an integral
        // Decimal keeps the exact path.
        assert_eq!(Scalar::Currency(1_000).compare(&Scalar::Decimal(0.1)), Some(Ordering::Equal));
        assert_eq!(Scalar::Integer(9_007_199_254_740_993).compare(&Scalar::Decimal(9_007_199_254_740_992.0)), Some(Ordering::Greater));
    }

    #[test]
    fn sort_cmp_orders_non_finite_numbers_transitively() {
        let neg_inf = ScalarKey::from(&Scalar::Decimal(f64::NEG_INFINITY));
        let tiny = ScalarKey::from(&Scalar::Decimal(-1.0e300));
        let zero = ScalarKey::from(&Scalar::Integer(0));
        let pos_inf = ScalarKey::from(&Scalar::DateTime(f64::INFINITY));
        let nan = ScalarKey::from(&Scalar::Decimal(f64::NAN));
        let date_nan = ScalarKey::from(&Scalar::DateTime(f64::NAN));
        let mut keys = vec![nan.clone(), pos_inf.clone(), zero.clone(), date_nan.clone(), neg_inf.clone(), tiny.clone()];
        keys.sort_by(|left, right| left.sort_cmp(right));
        assert_eq!(keys, vec![neg_inf.clone(), tiny.clone(), zero, pos_inf.clone(), nan.clone(), date_nan.clone()]);
        assert_eq!(nan.sort_cmp(&date_nan), Ordering::Equal, "all NaNs share the end of the order");
        assert_eq!(pos_inf.sort_cmp(&nan), Ordering::Less);
        assert_eq!(tiny.sort_cmp(&neg_inf), Ordering::Greater);
        // DAX's `compare` still reports NaN as unordered, while infinities order normally.
        assert_eq!(Scalar::Decimal(f64::NAN).compare(&Scalar::Integer(1)), None);
        assert_eq!(Scalar::Decimal(f64::NEG_INFINITY).compare(&Scalar::Integer(1)), Some(Ordering::Less));
        assert_eq!(Scalar::Decimal(f64::INFINITY).compare(&Scalar::Currency(10_000)), Some(Ordering::Greater));
    }

    #[test]
    fn relationship_keys_normalize_only_what_is_exact() {
        // Integer and currency amounts fold onto the decimal key a decimal column uses.
        assert_eq!(relationship_key_of(&ScalarKey::Integer(2)), relationship_key_of(&ScalarKey::Decimal(order_bits(2.0))));
        assert_eq!(relationship_key_of(&ScalarKey::Currency(20_000)), relationship_key_of(&ScalarKey::Decimal(order_bits(2.0))));
        // A currency amount whose major-unit division cannot round-trip keeps its own key.
        let huge = 5_500_000_000_000_001_i64;
        assert_ne!(
            relationship_key_of(&ScalarKey::Currency(huge)),
            relationship_key_of(&ScalarKey::Currency(huge + 1)),
            "two distinct currency keys must not collapse"
        );
        // A NaN serial never joins, so it keeps its variant instead of matching a decimal NaN.
        assert_ne!(
            relationship_key_of(&ScalarKey::from(&Scalar::DateTime(f64::NAN))),
            relationship_key_of(&ScalarKey::from(&Scalar::Decimal(f64::NAN))),
        );
    }
}
