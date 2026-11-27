//! Cell values and Excel's coercion and comparison rules.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Excel's error values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CellError {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    NA,
    GettingData,
    Spill,
    Calc,
    /// Circular reference that could not be resolved (shown as 0 by Excel; we keep it explicit).
    Circ,
    /// A Python cell's code raised an error, or Python stopped.
    Python,
    /// A Python cell is waiting to run.
    Busy,
    /// A Python cell ran longer than the time limit.
    Timeout,
    /// Python can't run here: the workbook's content isn't enabled, or this build has no Python.
    Blocked,
}

impl CellError {
    pub const ALL: [CellError; 14] = [
        CellError::Null,
        CellError::Div0,
        CellError::Value,
        CellError::Ref,
        CellError::Name,
        CellError::Num,
        CellError::NA,
        CellError::GettingData,
        CellError::Spill,
        CellError::Calc,
        CellError::Python,
        CellError::Busy,
        CellError::Timeout,
        CellError::Blocked,
    ];
    pub fn as_str(&self) -> &'static str {
        match self {
            CellError::Null => "#NULL!",
            CellError::Div0 => "#DIV/0!",
            CellError::Value => "#VALUE!",
            CellError::Ref => "#REF!",
            CellError::Name => "#NAME?",
            CellError::Num => "#NUM!",
            CellError::NA => "#N/A",
            CellError::GettingData => "#GETTING_DATA",
            CellError::Spill => "#SPILL!",
            CellError::Calc => "#CALC!",
            CellError::Circ => "#CIRC!",
            CellError::Python => "#PYTHON!",
            CellError::Busy => "#BUSY!",
            CellError::Timeout => "#TIMEOUT!",
            CellError::Blocked => "#BLOCKED!",
        }
    }
    /// `ERROR.TYPE` number. Microsoft documents 1 to 8; 9 (#SPILL!), 11 (#BLOCKED!) and 14 (#CALC!)
    /// are the numbers Excel returns. Microsoft documents no number for #PYTHON!, #BUSY! or
    /// #TIMEOUT!: 19, 20 and 21 are GridCraft's own choice, after the numbers Excel is known to use,
    /// and may change if Excel's numbers become known.
    pub fn code(&self) -> u32 {
        match self {
            CellError::Null => 1,
            CellError::Div0 => 2,
            CellError::Value => 3,
            CellError::Ref => 4,
            CellError::Name => 5,
            CellError::Num => 6,
            CellError::NA => 7,
            CellError::GettingData => 8,
            CellError::Spill => 9,
            CellError::Calc => 14,
            CellError::Circ => 15,
            CellError::Blocked => 11,
            CellError::Python => 19,
            CellError::Busy => 20,
            CellError::Timeout => 21,
        }
    }
    pub fn parse(s: &str) -> Option<CellError> {
        let u = s.to_ascii_uppercase();
        CellError::ALL.iter().chain([CellError::Circ].iter()).find(|e| e.as_str() == u).copied()
    }
}

impl fmt::Display for CellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Maximum total text bytes across keys in a [`TextIndex`] before indexing is declined.
const MAX_TEXT_INDEX_BYTES: usize = 8 * 1024 * 1024;

/// Case-insensitive exact-text lookup index over an [`Array`]'s elements.
#[derive(Default, Debug)]
#[doc(hidden)]
pub struct TextIndex {
    by_text: Option<std::collections::HashMap<Arc<str>, Vec<u32>>>,
    /// True if any text element contains a character whose Unicode `to_lowercase()` expands to
    /// multiple `char`s (such as U+0130 `İ` -> `"i\u{307}"`), where 1-to-1 char folding used by
    /// `COUNTIF`/`SUMIF`/`*IFS` differs from multi-char lowercase used by [`compare_text`].
    has_multichar_lower: bool,
}

impl TextIndex {
    /// Builds a case-insensitive text position index from `data`.
    fn build(data: &[Value]) -> Self {
        let mut by_text: std::collections::HashMap<Arc<str>, Vec<u32>> = std::collections::HashMap::new();
        let mut key_bytes = 0usize;
        let mut has_multichar_lower = false;
        for (i, v) in data.iter().enumerate() {
            if let Value::Text(t) = v {
                if t.is_ascii() && !t.bytes().any(|b| b.is_ascii_uppercase()) {
                    let entry = by_text.entry(Arc::clone(t)).or_insert_with(|| {
                        key_bytes = key_bytes.saturating_add(t.len());
                        Vec::new()
                    });
                    entry.push(i as u32);
                } else {
                    if !has_multichar_lower && has_multichar_lowercase(t) {
                        has_multichar_lower = true;
                    }
                    let k = lower_text_key(t);
                    if let Some(vec) = by_text.get_mut(k.as_str()) {
                        vec.push(i as u32);
                    } else {
                        key_bytes = key_bytes.saturating_add(k.len());
                        by_text.insert(Arc::from(k.into_boxed_str()), vec![i as u32]);
                    }
                }
                if key_bytes > MAX_TEXT_INDEX_BYTES {
                    return Self { by_text: None, has_multichar_lower };
                }
            }
        }
        Self { by_text: Some(by_text), has_multichar_lower }
    }

    /// Returns the 0-based positions whose text matches `pat` case-insensitively, or `None` when
    /// the array exceeded [`MAX_TEXT_INDEX_BYTES`].
    fn positions(&self, pat: &str) -> Option<&[u32]> {
        let by_text = self.by_text.as_ref()?;
        if pat.is_ascii() {
            if !pat.bytes().any(|b| b.is_ascii_uppercase()) {
                return Some(by_text.get(pat).map_or(&[], Vec::as_slice));
            }
            if pat.len() <= 128 {
                let mut buf = [0u8; 128];
                for (dst, src) in buf[..pat.len()].iter_mut().zip(pat.bytes()) {
                    *dst = src.to_ascii_lowercase();
                }
                if let Ok(s) = std::str::from_utf8(&buf[..pat.len()]) {
                    return Some(by_text.get(s).map_or(&[], Vec::as_slice));
                }
            }
        }
        let k = lower_text_key(pat);
        Some(by_text.get(k.as_str()).map_or(&[], Vec::as_slice))
    }
}

/// Exact-number lookup index over an [`Array`]'s elements (`0.0` and `-0.0` normalized to `+0.0`).
#[derive(Default, Debug)]
#[doc(hidden)]
pub struct NumberIndex {
    by_bits: std::collections::HashMap<u64, Vec<u32>>,
}

/// Canonical IEEE-754 bit pattern for exact numeric lookup (`-0.0` normalized to `+0.0`).
#[inline]
fn number_bits(n: f64) -> u64 {
    if n == 0.0 { 0.0f64.to_bits() } else { n.to_bits() }
}

/// Rounds `x` to 15 significant digits identically to [`compare_numbers`], with an O(1) fast path
/// for exact integers below 1e15 (which already have <= 15 significant digits).
#[inline]
fn round15_bits(x: f64) -> u64 {
    if x == 0.0 {
        return 0.0f64.to_bits();
    }
    if !x.is_finite() {
        return x.to_bits();
    }
    if x.fract() == 0.0 && x.abs() < 1e15 {
        return x.to_bits();
    }
    let r: f64 = format!("{x:.14e}").parse().unwrap_or(x);
    number_bits(r)
}

impl NumberIndex {
    /// Builds an exact numeric position index from `data`.
    fn build(data: &[Value]) -> Self {
        let mut by_bits: std::collections::HashMap<u64, Vec<u32>> = std::collections::HashMap::new();
        for (i, v) in data.iter().enumerate() {
            if let Value::Number(n) = v
                && !n.is_nan()
            {
                by_bits.entry(number_bits(*n)).or_default().push(i as u32);
            }
        }
        Self { by_bits }
    }

    /// Returns the 0-based positions whose numeric value equals `n` (`0.0 == -0.0`).
    fn positions(&self, n: f64) -> &[u32] {
        if n.is_nan() {
            return &[];
        }
        self.by_bits.get(&number_bits(n)).map_or(&[], Vec::as_slice)
    }
}

/// 15-significant-digit numeric equality index for `COUNTIF`/`SUMIF`/`*IFS` criteria matching:
/// indexes both `Value::Number` and numeric-text `Value::Text` cells (matching Excel's criteria
/// rule that `"1"` equals `1` and 15-sig-digit rounding).
#[derive(Default, Debug)]
#[doc(hidden)]
pub struct CriteriaNumberIndex {
    by_round15: std::collections::HashMap<u64, Vec<u32>>,
}

impl CriteriaNumberIndex {
    fn build(data: &[Value]) -> Self {
        let mut by_round15: std::collections::HashMap<u64, Vec<u32>> = std::collections::HashMap::new();
        for (i, v) in data.iter().enumerate() {
            let n = match v {
                Value::Number(x) if x.is_finite() => Some(*x),
                Value::Text(t) => crate::parse::parse_number_text(t).filter(|x| x.is_finite()),
                _ => None,
            };
            if let Some(n) = n {
                by_round15.entry(round15_bits(n)).or_default().push(i as u32);
            }
        }
        Self { by_round15 }
    }

    fn positions(&self, n: f64) -> &[u32] {
        if !n.is_finite() {
            return &[];
        }
        self.by_round15.get(&round15_bits(n)).map_or(&[], Vec::as_slice)
    }
}

/// Lowercases `s` for case-insensitive text indexing.
fn lower_text_key(s: &str) -> String {
    if s.is_ascii() { s.to_ascii_lowercase() } else { s.chars().flat_map(char::to_lowercase).collect() }
}

/// Whether `s` contains a non-ASCII character whose Unicode `to_lowercase()` expands to >1 `char`
/// (for example U+0130 `İ` -> `"i\u{307}"`).
#[inline]
fn has_multichar_lowercase(s: &str) -> bool {
    !s.is_ascii() && s.chars().any(|c| !c.is_ascii() && c.to_lowercase().nth(1).is_some())
}

/// A 2-D array of values (row-major). Always at least 1×1.
///
/// Indexing assumes `data` holds `rows × cols` values. Loading doesn't check that (the fields are
/// public, so a file can say anything): whoever loads values from a file checks them with
/// [`Value::is_well_formed`] and repairs what fails (#2160).
#[derive(Debug, Serialize, Deserialize)]
pub struct Array {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<Value>,
    #[serde(skip)]
    #[doc(hidden)]
    pub text_index: std::sync::OnceLock<TextIndex>,
    #[serde(skip)]
    #[doc(hidden)]
    pub text_queries: std::sync::atomic::AtomicU32,
    #[serde(skip)]
    #[doc(hidden)]
    pub number_index: std::sync::OnceLock<NumberIndex>,
    #[serde(skip)]
    #[doc(hidden)]
    pub number_queries: std::sync::atomic::AtomicU32,
    #[serde(skip)]
    #[doc(hidden)]
    pub criteria_number_index: std::sync::OnceLock<CriteriaNumberIndex>,
    #[serde(skip)]
    #[doc(hidden)]
    pub criteria_number_queries: std::sync::atomic::AtomicU32,
    /// Cached positions where `compare(v, &Value::Empty) == Ordering::Equal` (`Empty`, `0.0`,
    /// `""`, `FALSE`), built lazily on the second query for arrays of >= 64 elements.
    #[serde(skip)]
    #[doc(hidden)]
    pub empty_eq_index: std::sync::OnceLock<Vec<u32>>,
    #[serde(skip)]
    #[doc(hidden)]
    pub empty_eq_queries: std::sync::atomic::AtomicU32,
    /// Cached content scan bitflags: 0 = unknown, bit 0 = scanned, bit 1 = has errors,
    /// bit 2 = has text.
    #[serde(skip)]
    #[doc(hidden)]
    pub error_state: std::sync::atomic::AtomicU8,
}

impl Default for Array {
    fn default() -> Self {
        Array::scalar(Value::Empty)
    }
}

impl Clone for Array {
    fn clone(&self) -> Self {
        Array {
            rows: self.rows,
            cols: self.cols,
            data: self.data.clone(),
            text_index: std::sync::OnceLock::new(),
            text_queries: std::sync::atomic::AtomicU32::new(0),
            number_index: std::sync::OnceLock::new(),
            number_queries: std::sync::atomic::AtomicU32::new(0),
            criteria_number_index: std::sync::OnceLock::new(),
            criteria_number_queries: std::sync::atomic::AtomicU32::new(0),
            empty_eq_index: std::sync::OnceLock::new(),
            empty_eq_queries: std::sync::atomic::AtomicU32::new(0),
            error_state: std::sync::atomic::AtomicU8::new(0),
        }
    }
}
impl PartialEq for Array {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows && self.cols == other.cols && self.data == other.data
    }
}

impl Array {
    fn with_data(rows: usize, cols: usize, data: Vec<Value>) -> Array {
        Array {
            rows,
            cols,
            data,
            text_index: std::sync::OnceLock::new(),
            text_queries: std::sync::atomic::AtomicU32::new(0),
            number_index: std::sync::OnceLock::new(),
            number_queries: std::sync::atomic::AtomicU32::new(0),
            criteria_number_index: std::sync::OnceLock::new(),
            criteria_number_queries: std::sync::atomic::AtomicU32::new(0),
            empty_eq_index: std::sync::OnceLock::new(),
            empty_eq_queries: std::sync::atomic::AtomicU32::new(0),
            error_state: std::sync::atomic::AtomicU8::new(0),
        }
    }
    pub fn new(rows: usize, cols: usize, data: Vec<Value>) -> Option<Array> {
        if rows == 0 || cols == 0 || rows.checked_mul(cols)? != data.len() {
            return None;
        }
        Some(Array::with_data(rows, cols, data))
    }
    pub fn filled(rows: usize, cols: usize, v: Value) -> Array {
        let (rows, cols) = (rows.max(1), cols.max(1));
        Array::with_data(rows, cols, vec![v; rows.saturating_mul(cols)])
    }
    pub fn scalar(v: Value) -> Array {
        Array::with_data(1, 1, vec![v])
    }
    pub fn column(v: Vec<Value>) -> Array {
        if v.is_empty() {
            return Array::scalar(Value::Error(CellError::Calc));
        }
        Array::with_data(v.len(), 1, v)
    }
    pub fn row(v: Vec<Value>) -> Array {
        if v.is_empty() {
            return Array::scalar(Value::Error(CellError::Calc));
        }
        Array::with_data(1, v.len(), v)
    }
    pub fn get(&self, r: usize, c: usize) -> Option<&Value> {
        if r >= self.rows || c >= self.cols {
            return None;
        }
        self.data.get(r * self.cols + c)
    }
    /// Excel's broadcasting read: a 1-row or 1-column array repeats along that axis; outside the
    /// array is `#N/A`.
    pub fn get_broadcast(&self, r: usize, c: usize) -> Value {
        let rr = if self.rows == 1 { 0 } else { r };
        let cc = if self.cols == 1 { 0 } else { c };
        self.get(rr, cc).cloned().unwrap_or(Value::Error(CellError::NA))
    }
    pub fn transpose(&self) -> Array {
        let mut data = Vec::with_capacity(self.data.len());
        for c in 0..self.cols {
            for r in 0..self.rows {
                data.push(self.get(r, c).cloned().unwrap_or(Value::Empty));
            }
        }
        Array::with_data(self.cols, self.rows, data)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Value> {
        self.data.iter()
    }
    /// Positions (0-based into `data`, ascending) whose value is `Value::Text` equal to `pat`
    /// under [`text_eq`], or `None` when the array is too small to index or only queried once.
    pub fn text_positions(&self, pat: &str) -> Option<&[u32]> {
        if self.data.len() < 64 {
            return None;
        }
        if self.text_index.get().is_none() && self.text_queries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            return None;
        }
        self.text_index.get_or_init(|| TextIndex::build(&self.data)).positions(pat)
    }
    /// Positions (0-based into `data`, ascending) whose `Value::Text` equals `pat` under 1-to-1
    /// character lowercase folding (`COUNTIF`/`SUMIF`/`*IFS`), or `None` when the array is too
    /// small, queried once, or either the array or `pat` contains a multi-char Unicode lowercase
    /// expansion such as U+0130 `İ` -> `"i\u{307}"`.
    pub fn criteria_text_positions(&self, pat: &str) -> Option<&[u32]> {
        if self.data.len() < 64 || has_multichar_lowercase(pat) {
            return None;
        }
        if self.text_index.get().is_none() && self.text_queries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            return None;
        }
        let idx = self.text_index.get_or_init(|| TextIndex::build(&self.data));
        if idx.has_multichar_lower {
            return None;
        }
        idx.positions(pat)
    }
    /// Positions (0-based into `data`, ascending) whose value is `Value::Number` equal to `n`
    /// (`0.0 == -0.0`), or `None` when the array is too small to index or only queried once.
    pub fn number_positions(&self, n: f64) -> Option<&[u32]> {
        if self.data.len() < 64 {
            return None;
        }
        if self.number_index.get().is_none() && self.number_queries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            return None;
        }
        Some(self.number_index.get_or_init(|| NumberIndex::build(&self.data)).positions(n))
    }
    /// Positions (0-based into `data`, ascending) whose value satisfies Excel numeric criteria
    /// equality (`COUNTIF`/`SUMIF`/`*IFS`: `Value::Number` or numeric `Value::Text` equal under
    /// 15-significant-digit [`compare_numbers`]), or `None` when too small or only queried once.
    pub fn criteria_number_positions(&self, n: f64) -> Option<&[u32]> {
        if self.data.len() < 64 || !n.is_finite() {
            return None;
        }
        if self.criteria_number_index.get().is_none() && self.criteria_number_queries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            return None;
        }
        Some(self.criteria_number_index.get_or_init(|| CriteriaNumberIndex::build(&self.data)).positions(n))
    }
    /// Positions (0-based into `data`, ascending) where `compare(v, &Value::Empty) == Equal`
    /// (`Value::Empty`, `Value::Number(0.0)`, `Value::Text("")`, `Value::Bool(false)`), or `None`
    /// when the array is too small to index or only queried once. Exact for `Value::Empty` and a
    /// tight superset for `""`, `0.0`, and `FALSE`.
    pub fn empty_eq_positions(&self) -> Option<&[u32]> {
        if self.data.len() < 64 {
            return None;
        }
        if self.empty_eq_index.get().is_none() && self.empty_eq_queries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            return None;
        }
        Some(
            self.empty_eq_index
                .get_or_init(|| {
                    self.data
                        .iter()
                        .enumerate()
                        .filter_map(|(i, v)| {
                            let is_eq = match v {
                                Value::Empty | Value::Bool(false) => true,
                                Value::Number(n) => *n == 0.0,
                                Value::Text(t) => t.is_empty(),
                                _ => false,
                            };
                            is_eq.then_some(i as u32)
                        })
                        .collect()
                })
                .as_slice(),
        )
    }
    fn scan_flags(&self) -> u8 {
        let flags = self.error_state.load(std::sync::atomic::Ordering::Relaxed);
        if flags != 0 {
            return flags;
        }
        let mut computed = 1u8;
        for v in &self.data {
            match v {
                Value::Error(_) => computed |= 2,
                Value::Text(_) => computed |= 4,
                _ => {}
            }
            if computed == (1 | 2 | 4) {
                break;
            }
        }
        self.error_state.store(computed, std::sync::atomic::Ordering::Relaxed);
        computed
    }
    /// Whether any element of `data` is `Value::Error` (cached after first check).
    pub fn has_errors(&self) -> bool {
        (self.scan_flags() & 2) != 0
    }
    /// Whether any element of `data` is `Value::Text` (cached after first check).
    pub fn has_text(&self) -> bool {
        (self.scan_flags() & 4) != 0
    }
    /// Whether a text, number, or empty-equality lookup index has been built on this array.
    pub fn has_lookup_index(&self) -> bool {
        self.text_index.get().is_some_and(|idx| idx.by_text.is_some())
            || self.number_index.get().is_some()
            || self.criteria_number_index.get().is_some()
            || self.empty_eq_index.get().is_some_and(|v| !v.is_empty())
    }
}

/// A cell value or an intermediate formula result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "t", content = "v")]
pub enum Value {
    #[default]
    Empty,
    Number(f64),
    Text(Arc<str>),
    Bool(bool),
    Error(CellError),
    Array(Arc<Array>),
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::number(v)
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Text(Arc::from(v))
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Text(Arc::from(v))
    }
}
impl From<CellError> for Value {
    fn from(v: CellError) -> Self {
        Value::Error(v)
    }
}
impl From<Array> for Value {
    fn from(a: Array) -> Self {
        Value::Array(Arc::new(a))
    }
}

impl Value {
    /// Whether every array in this value, including arrays nested in another array's values, is
    /// at least 1×1 and holds exactly `rows × cols` values, as indexing assumes. Values built in
    /// code always are; values loaded from a file may not be (#2160). Walks without recursion,
    /// so a deeply nested value can't overflow the stack.
    pub fn is_well_formed(&self) -> bool {
        let mut pending = vec![self];
        while let Some(v) = pending.pop() {
            if let Value::Array(a) = v {
                if a.rows == 0 || a.cols == 0 || a.rows.checked_mul(a.cols) != Some(a.data.len()) {
                    return false;
                }
                pending.extend(a.data.iter().filter(|x| matches!(x, Value::Array(_))));
            }
        }
        true
    }

    /// A number, or `#NUM!` when it is NaN or infinite (Excel never stores those).
    pub fn number(v: f64) -> Value {
        if v.is_finite() { Value::Number(if v == 0.0 { 0.0 } else { v }) } else { Value::Error(CellError::Num) }
    }
    pub fn text(s: impl Into<Arc<str>>) -> Value {
        Value::Text(s.into())
    }
    pub fn is_empty(&self) -> bool {
        matches!(self, Value::Empty)
    }
    pub fn is_error(&self) -> bool {
        matches!(self, Value::Error(_))
    }
    pub fn is_number(&self) -> bool {
        matches!(self, Value::Number(_))
    }
    pub fn is_text(&self) -> bool {
        matches!(self, Value::Text(_))
    }
    pub fn as_error(&self) -> Option<CellError> {
        if let Value::Error(e) = self { Some(*e) } else { None }
    }
    pub fn as_f64(&self) -> Option<f64> {
        if let Value::Number(n) = self { Some(*n) } else { None }
    }
    pub fn as_text(&self) -> Option<&str> {
        if let Value::Text(t) = self { Some(t) } else { None }
    }
    /// Top-left element of an array, the value itself otherwise.
    pub fn scalar(&self) -> Value {
        match self {
            Value::Array(a) => a.data.first().cloned().unwrap_or(Value::Empty),
            v => v.clone(),
        }
    }

    /// Coercion to a number as arithmetic does it: empty = 0, TRUE = 1, numeric text parses
    /// (including dates, times, percentages and currency), other text = `#VALUE!`.
    pub fn to_number(&self) -> Result<f64, CellError> {
        self.to_number_in(crate::DateSystem::D1900)
    }
    /// [`Value::to_number`] with date text read in the given workbook date system.
    pub fn to_number_in(&self, sys: crate::DateSystem) -> Result<f64, CellError> {
        match self {
            Value::Empty => Ok(0.0),
            Value::Number(n) => Ok(*n),
            Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Value::Text(t) => crate::parse::parse_number_text_in(t, sys).ok_or(CellError::Value),
            Value::Error(e) => Err(*e),
            Value::Array(a) => a.data.first().map(|v| v.to_number_in(sys)).unwrap_or(Ok(0.0)),
        }
    }
    /// Coercion to text as `&` does it.
    pub fn to_text(&self) -> Result<String, CellError> {
        match self {
            Value::Empty => Ok(String::new()),
            Value::Number(n) => Ok(number_to_text(*n)),
            Value::Bool(b) => Ok(if *b { "TRUE".into() } else { "FALSE".into() }),
            Value::Text(t) => Ok(t.to_string()),
            Value::Error(e) => Err(*e),
            Value::Array(a) => a.data.first().map(Value::to_text).unwrap_or(Ok(String::new())),
        }
    }
    /// Coercion to a boolean as `IF` does it.
    pub fn to_bool(&self) -> Result<bool, CellError> {
        match self {
            Value::Empty => Ok(false),
            Value::Number(n) => Ok(*n != 0.0),
            Value::Bool(b) => Ok(*b),
            Value::Text(t) => {
                if t.eq_ignore_ascii_case("TRUE") {
                    Ok(true)
                } else if t.eq_ignore_ascii_case("FALSE") {
                    Ok(false)
                } else {
                    Err(CellError::Value)
                }
            }
            Value::Error(e) => Err(*e),
            Value::Array(a) => a.data.first().map(Value::to_bool).unwrap_or(Ok(false)),
        }
    }
    /// Display text with General formatting (for logs, CSV and tests).
    pub fn display(&self) -> String {
        match self {
            Value::Error(e) => e.as_str().to_string(),
            Value::Array(a) => a.data.first().map(Value::display).unwrap_or_default(),
            v => v.to_text().unwrap_or_default(),
        }
    }
    /// Type rank for comparison and sorting: numbers < text < booleans < errors; empty sorts last.
    fn rank(&self) -> u8 {
        match self {
            Value::Number(_) => 0,
            Value::Text(_) => 1,
            Value::Bool(_) => 2,
            Value::Error(_) => 3,
            Value::Empty => 4,
            Value::Array(_) => 5,
        }
    }
}

/// Excel's comparison for `=`, `<`… operators. Text compares case-insensitively; empty acts as
/// 0, "" or FALSE depending on the other side. Errors are handled by the caller.
pub fn compare(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Empty, Value::Empty) => Ordering::Equal,
        (Value::Empty, Value::Number(n)) => compare_numbers(0.0, *n),
        (Value::Number(n), Value::Empty) => compare_numbers(*n, 0.0),
        (Value::Empty, Value::Text(t)) => {
            if t.is_empty() {
                Ordering::Equal
            } else {
                Ordering::Less
            }
        }
        (Value::Text(t), Value::Empty) => {
            if t.is_empty() {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        }
        (Value::Empty, Value::Bool(b)) => false.cmp(b),
        (Value::Bool(b), Value::Empty) => b.cmp(&false),
        (Value::Number(x), Value::Number(y)) => compare_numbers(*x, *y),
        (Value::Text(x), Value::Text(y)) => compare_text(x, y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Error(x), Value::Error(y)) => x.code().cmp(&y.code()),
        _ => a.rank().cmp(&b.rank()),
    }
}

/// Compares numbers the way Excel does: both are rounded to 15 significant digits first, so binary
/// noise such as `0.1+0.2` versus `0.3` counts as equal.
pub fn compare_numbers(a: f64, b: f64) -> Ordering {
    fn round15(x: f64) -> f64 {
        if !x.is_finite() || x == 0.0 { x } else { format!("{x:.14e}").parse().unwrap_or(x) }
    }
    if a == b {
        return Ordering::Equal;
    }
    // Numbers further apart than the 15th digit can't round together, and rounding keeps their
    // order: skip the text round trip (this is on the sort and lookup hot path).
    if (a - b).abs() > a.abs().max(b.abs()) * 1e-13 {
        return a.partial_cmp(&b).unwrap_or(Ordering::Equal);
    }
    round15(a).partial_cmp(&round15(b)).unwrap_or(Ordering::Equal)
}

/// Case-insensitive text order in three levels, as Excel's collation sorts: first by letters and
/// digits alone (Arabic marks, tatweel and invisible format characters skipped, Arabic-Indic digits
/// read as digits); then, letter by letter, by the marks on each letter (none first, then in
/// Excel's mark order) and the digit script (ASCII, Arabic-Indic, Extended Arabic-Indic); then, to
/// break a remaining tie, by every character (Unicode lowercase). Only text that is equal at the
/// last level compares equal.
pub fn compare_text(a: &str, b: &str) -> Ordering {
    if !(a.is_ascii() && b.is_ascii()) {
        let primary = primary_chars(a).cmp(primary_chars(b));
        if primary != Ordering::Equal {
            return primary;
        }
        let secondary = secondary_weights(a).cmp(secondary_weights(b));
        if secondary != Ordering::Equal {
            return secondary;
        }
    }
    lowercase_chars(a).cmp(lowercase_chars(b))
}

fn lowercase_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().flat_map(char::to_lowercase)
}

/// Characters Excel's text order skips entirely: tatweel and invisible format characters (soft
/// hyphen, combining grapheme joiner, zero-width (non-)joiner, bidi marks, embeddings, overrides
/// and isolates, word joiner, byte order mark). The zero-width space is not one.
fn ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{0640}'
            | '\u{200C}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Arabic combining marks in the order Excel sorts a letter carrying them; an unmarked letter
/// sorts before all of them. Measured in Excel 16.0 (build 20527, en-US) with one mark on a letter.
/// U+06D6 and U+06D7 sort as letters in Excel, so they are not listed.
const ARABIC_MARK_ORDER: [char; 48] = [
    '\u{06EC}', '\u{0611}', '\u{0612}', '\u{0613}', '\u{0614}', '\u{06DB}', '\u{0656}', '\u{0657}', '\u{0610}', '\u{06EB}', '\u{0615}', '\u{06D9}',
    '\u{06E4}', '\u{06E1}', '\u{06DA}', '\u{06DC}', '\u{06EA}', '\u{06E3}', '\u{06D8}', '\u{0655}', '\u{065F}', '\u{0654}', '\u{06E7}', '\u{0653}',
    '\u{06E8}', '\u{06ED}', '\u{06E2}', '\u{0658}', '\u{064B}', '\u{064C}', '\u{064D}', '\u{064E}', '\u{064F}', '\u{0650}', '\u{0652}', '\u{0651}',
    '\u{0670}', '\u{0659}', '\u{065A}', '\u{065B}', '\u{065C}', '\u{065D}', '\u{065E}', '\u{0616}', '\u{0617}', '\u{0618}', '\u{0619}', '\u{061A}',
];

/// Rank of an Arabic mark that letter order skips (its index in `ARABIC_MARK_ORDER`).
fn arabic_mark_rank(c: char) -> Option<u16> {
    ARABIC_MARK_ORDER.iter().position(|&m| m == c).and_then(|i| u16::try_from(i).ok())
}

/// Digit script of `c` (0 ASCII, 1 Arabic-Indic, 2 Extended Arabic-Indic) and its ASCII digit.
fn digit(c: char) -> Option<(u16, char)> {
    let (script, zero) = match c {
        '0'..='9' => return Some((0, c)),
        '\u{0660}'..='\u{0669}' => (1, 0x0660),
        '\u{06F0}'..='\u{06F9}' => (2, 0x06F0),
        _ => return None,
    };
    char::from_u32(u32::from(c) - zero + u32::from('0')).map(|d| (script, d))
}

/// The characters that decide text order before any tie-break.
fn primary_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    lowercase_chars(s).filter_map(|c| if ignorable(c) || arabic_mark_rank(c).is_some() { None } else { Some(digit(c).map_or(c, |(_, d)| d)) })
}

/// The second level, for text whose primary characters are equal: per letter, its digit script and
/// then its marks, the letters' lists closed by 0 so that an unmarked letter sorts first. Marks
/// before the first letter form a list of their own.
fn secondary_weights(s: &str) -> impl Iterator<Item = u16> + '_ {
    lowercase_chars(s)
        .filter(|&c| !ignorable(c))
        .flat_map(|c| match arabic_mark_rank(c) {
            Some(rank) => [Some(rank.saturating_add(1)), None],
            None => [Some(0), Some(digit(c).map_or(0, |(script, _)| script))],
        })
        .flatten()
        .chain(std::iter::once(0))
}

/// Sorting order used by Sort (ascending): numbers, text, booleans, errors, then blanks last.
/// Numbers compare exactly, not at the 15 digits of [`compare`]. Observed in Excel 365: SORT,
/// SORTBY, Data > Sort, the AutoFilter sort and table sort all put 0.3 before `=0.1+0.2`
/// (0.30000000000000004) ascending and after it descending, whatever the input order.
pub fn sort_compare(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Empty, Value::Empty) => Ordering::Equal,
        (Value::Empty, _) => Ordering::Greater,
        (_, Value::Empty) => Ordering::Less,
        (Value::Error(_), Value::Error(_)) => Ordering::Equal,
        (Value::Number(x), Value::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        _ => compare(a, b),
    }
}

/// Number → text the way Excel converts in `&`, CONCAT and TEXTJOIN: at most 15 significant
/// digits, rounded first; scientific from 1E+15, below 1E-9, and wherever the decimal would be
/// longer than 21 characters, not counting the sign (`0.` plus 19 decimals). Excel-verified only
/// for positive 15-digit mantissas: `0.0000692361330972509` stays decimal and
/// `1.28233995888454E-06` does not, as Excel caches them. The limit for shorter mantissas from
/// 1E-6 to 1E-9 (e.g. `0.0000099999999999999` decimal) and for negatives (sign excluded) are
/// inferred.
pub fn number_to_text(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".into();
    }
    // Round to 15 significant digits first, then pick decimal or scientific from the rounded
    // magnitude, so 999999999999999.5 reads `1E+15`, never a 16-digit integer.
    let sci = format!("{:.14e}", n);
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mag: i32 = exp.parse().unwrap_or(0);
    let sig = mant.bytes().filter(u8::is_ascii_digit).count() - mant.bytes().rev().take_while(|&b| b == b'0').count();
    // Characters after `0.` for |n| < 1: the leading zeros, then the significant digits.
    let decimals_below_one = -mag - 1 + sig as i32;
    if !(-9..15).contains(&mag) || decimals_below_one > 19 {
        return sci_text_from_parts(mant, mag);
    }
    // Check the rounded value near 1e15 without parsing the scientific string for every
    // number literal a formula prints.
    if n.abs() >= 9.999_999_999_999_9e14 && sci.parse::<f64>().is_ok_and(|r| r.abs() >= 1e15) {
        return sci_text_from_parts(mant, mag);
    }
    // 15 significant digits, trailing zeros trimmed.
    let decimals = (14 - mag).clamp(0, 30) as usize;
    let mut s = format!("{:.*}", decimals, n);
    let trimmed = trimmed_decimal(&s);
    let trimmed_len = trimmed.len();
    if trimmed == "0" && s.starts_with('-') {
        s.remove(0);
    }
    s.truncate(trimmed_len);
    s
}

/// Removes trailing zeros (and a trailing point) from a decimal string.
pub fn trim_decimal(s: &str) -> String {
    trimmed_decimal(s).to_owned()
}

fn trimmed_decimal(s: &str) -> &str {
    if s.contains('.') {
        let t = s.trim_end_matches('0').trim_end_matches('.');
        if t == "-0" { "0" } else { t }
    } else {
        s
    }
}

/// Scientific text like `1.23456789012346E+15` with up to `sig` significant digits.
pub fn sci_text(n: f64, sig: usize) -> String {
    let s = format!("{:.*e}", sig.saturating_sub(1), n);
    let Some((mant, exp)) = s.split_once('e') else { return s };
    sci_text_from_parts(mant, exp.parse().unwrap_or(0))
}

fn sci_text_from_parts(mant: &str, exp: i32) -> String {
    let mant = trimmed_decimal(mant);
    format!("{mant}E{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

/// Longest text a cell can hold, in UTF-16 code units: Excel's limit,
/// [`MAX_CELL_CHARS`](crate::addr::MAX_CELL_CHARS), as a `usize`.
pub const MAX_TEXT_CHARS: usize = crate::addr::MAX_CELL_CHARS as usize;

/// `s` cut to [`MAX_TEXT_CHARS`] UTF-16 code units without splitting a Unicode scalar value.
pub fn cap_text(mut s: String) -> String {
    if s.len() > MAX_TEXT_CHARS {
        let mut units = 0;
        if let Some((i, _)) = s.char_indices().find(|(_, c)| {
            units += c.len_utf16();
            units > MAX_TEXT_CHARS
        }) {
            s.truncate(i);
        }
    }
    s
}

/// `v` with text cut to [`MAX_TEXT_CHARS`] UTF-16 code units; other values pass through.
pub fn cap_value(v: Value) -> Value {
    match v {
        Value::Text(t) if t.len() > MAX_TEXT_CHARS => Value::text(cap_text(t.to_string())),
        v => v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_of_an_array_shows_a_leading_error() {
        let a = Value::from(Array::scalar(Value::Error(CellError::Div0)));
        assert_eq!(a.display(), Value::Error(CellError::Div0).display());
        assert!(!a.display().is_empty());
    }

    #[test]
    fn a_loaded_array_is_checked_by_is_well_formed() {
        // #2160: indexing assumes `data.len() == rows * cols`. A file can say otherwise; loading
        // keeps what it says and `is_well_formed` tells the loader to repair it.
        let number = |n: f64| Value::Number(n);
        let loaded = |json: &str| serde_json::from_str::<Value>(json).unwrap();
        for bad in [
            r#"{"t":"Array","v":{"rows":3,"cols":2,"data":[{"t":"Number","v":1.0}]}}"#,
            r#"{"t":"Array","v":{"rows":0,"cols":1,"data":[]}}"#,
            r#"{"t":"Array","v":{"rows":18446744073709551615,"cols":2,"data":[]}}"#,
            // Nested in a well-formed array.
            r#"{"t":"Array","v":{"rows":1,"cols":2,"data":[{"t":"Number","v":1.0},{"t":"Array","v":{"rows":2,"cols":2,"data":[]}}]}}"#,
        ] {
            assert!(!loaded(bad).is_well_formed(), "{bad}");
        }
        let ok = Value::from(Array::new(1, 2, vec![number(1.0), Value::from(Array::scalar(number(2.0)))]).unwrap());
        let back = loaded(&serde_json::to_string(&ok).unwrap());
        assert_eq!(back, ok, "what is saved loads back unchanged");
        assert!(back.is_well_formed() && number(1.0).is_well_formed() && Value::Empty.is_well_formed());
    }

    #[test]
    fn number_text() {
        assert_eq!(number_to_text(1.0), "1");
        assert_eq!(number_to_text(-2.5), "-2.5");
        assert_eq!(number_to_text(0.1 + 0.2), "0.3");
        assert_eq!(number_to_text(123456789012345.0), "123456789012345");
        assert_eq!(number_to_text(1e15), "1E+15");
        assert_eq!(number_to_text(1234567890123456.0), "1.23456789012346E+15");
        assert_eq!(number_to_text(0.0001), "0.0001");
        assert_eq!(number_to_text(1e-10), "1E-10");
        assert_eq!(number_to_text(1e15 - 0.5), "1E+15");
        assert_eq!(number_to_text(1e15 - 0.1), "1E+15");
        assert_eq!(number_to_text(-(1e15 - 0.5)), "-1E+15");
        assert_eq!(number_to_text(999999999999999.0), "999999999999999");
        assert_eq!(number_to_text(9.999999999999999e-10), "0.000000001");
        assert_eq!(number_to_text(-9.999999999999999e-10), "-0.000000001");
        assert_eq!(number_to_text(1.0 / 3.0), "0.333333333333333");
    }

    /// Excel switches to scientific when the 15-digit decimal would be longer than 21 characters
    /// (`0.` plus 19 decimals). Excel-verified: IMTAN, IMSECH, IMCSCH and IMEXP results cached by
    /// Excel for Mac in the `formulas` project's test.xlsx (ENGINEERING!S53, R47, S37, V37, V39).
    #[test]
    fn number_text_small_magnitudes() {
        assert_eq!(number_to_text(6.92361330972509e-5), "0.0000692361330972509");
        assert_eq!(number_to_text(2.41377759972715e-4), "0.000241377759972715");
        assert_eq!(number_to_text(1.28233995888454e-6), "1.28233995888454E-06");
        assert_eq!(number_to_text(-4.48088972789593e-6), "-4.48088972789593E-06");
        assert_eq!(number_to_text(5.98317105631764e-7), "5.98317105631764E-07");
        assert_eq!(number_to_text(-2.99158552811404e-7), "-2.99158552811404E-07");
        // Just below powers of ten: the 21-character limit, and the rounded magnitude.
        assert_eq!(number_to_text(9.99999999999999e-5), "0.0000999999999999999");
        assert_eq!(number_to_text(9.99999999999999e-6), "9.99999999999999E-06");
        assert_eq!(number_to_text(9.9999999999999e-6), "0.0000099999999999999");
        assert_eq!(number_to_text(9.99999999999999e-9), "9.99999999999999E-09");
        assert_eq!(number_to_text(-9.99999999999999e-9), "-9.99999999999999E-09");
        assert_eq!(number_to_text(9.99999999999999e-10), "9.99999999999999E-10");
        assert_eq!(number_to_text(9.999999999999999e-6), "0.00001");
        assert_eq!(number_to_text(0.00001), "0.00001");
        assert_eq!(number_to_text(0.000001), "0.000001");
        assert_eq!(number_to_text(1.5e-9), "0.0000000015");
        // Large side: 15 significant digits, scientific from 1E+15.
        assert_eq!(number_to_text(99999999999999.9), "99999999999999.9");
        assert_eq!(number_to_text(999999999999999.4), "999999999999999");
        assert_eq!(number_to_text(9999999999999998.0), "1E+16");
        assert_eq!(number_to_text(9.99999999999999e15), "9.99999999999999E+15");
    }

    #[test]
    fn number_text_rounds_up_to_scientific_boundary() {
        assert_eq!(number_to_text(999999999999999.9), "1E+15");
        assert_eq!(number_to_text(-999999999999999.9), "-1E+15");
        assert_eq!(number_to_text(999999999999999.0), "999999999999999");
        assert_eq!(number_to_text(999999999999999.5), "1E+15");
        assert_eq!(number_to_text(999999999999999.4), "999999999999999");
        assert_eq!(number_to_text(999999999999989.9), "999999999999990");
    }

    #[test]
    fn coercion() {
        assert_eq!(Value::from("12").to_number(), Ok(12.0));
        assert_eq!(Value::from(" 1,234.5 ").to_number(), Ok(1234.5));
        assert_eq!(Value::from("50%").to_number(), Ok(0.5));
        assert_eq!(Value::from("abc").to_number(), Err(CellError::Value));
        assert_eq!(Value::Bool(true).to_number(), Ok(1.0));
        assert_eq!(Value::Empty.to_text(), Ok(String::new()));
        assert_eq!(Value::from("true").to_bool(), Ok(true));
        assert!(Value::number(f64::NAN).is_error());
    }

    #[test]
    fn comparisons() {
        assert_eq!(compare(&Value::from("abc"), &Value::from("ABC")), Ordering::Equal);
        assert_eq!(compare(&Value::Number(5.0), &Value::from("1")), Ordering::Less);
        assert_eq!(compare(&Value::from("z"), &Value::Bool(false)), Ordering::Less);
        assert_eq!(compare(&Value::Empty, &Value::Number(0.0)), Ordering::Equal);
        assert_eq!(sort_compare(&Value::Empty, &Value::Number(1.0)), Ordering::Greater);
    }

    #[test]
    fn cap_text_uses_utf16_units_without_splitting_surrogate_pairs() {
        let face = "😀";
        assert_eq!(cap_text("x".repeat(MAX_TEXT_CHARS)), "x".repeat(MAX_TEXT_CHARS));
        assert_eq!(cap_text("x".repeat(MAX_TEXT_CHARS + 1)), "x".repeat(MAX_TEXT_CHARS));
        assert_eq!(cap_text(format!("{}{}", "x".repeat(MAX_TEXT_CHARS - 2), face)), format!("{}{}", "x".repeat(MAX_TEXT_CHARS - 2), face));
        assert_eq!(cap_text(format!("{}{}", "x".repeat(MAX_TEXT_CHARS - 1), face)), "x".repeat(MAX_TEXT_CHARS - 1));
        assert_eq!(cap_text(face.repeat(16_384)), face.repeat(16_383));
    }

    #[test]
    fn arabic_diacritics_sort_with_their_base_letter() {
        assert_eq!(compare_text("بَاب", "بيت"), Ordering::Less);
        assert_eq!(compare_text("بيت", "بَاب"), Ordering::Greater);
        assert_eq!(compare_text("كِتاب", "كتب"), Ordering::Less);
        assert_eq!(compare_text("رحمٰن", "رحمي"), Ordering::Less);
        assert_eq!(compare(&Value::from("بَاب"), &Value::from("بيت")), Ordering::Less);
    }

    #[test]
    fn arabic_indic_digits_sort_with_digits() {
        assert_eq!(compare_text("١٢", "ب"), Ordering::Less);
        assert_eq!(compare_text("۱۲", "ب"), Ordering::Less);
        assert_eq!(compare_text("١", "a"), Ordering::Less);
        assert_eq!(compare_text("١٢", "13"), Ordering::Less);
        assert_eq!(compare_text("۱۴", "13"), Ordering::Greater);
    }

    #[test]
    fn tatweel_and_bidi_marks_do_not_move_sort_order() {
        assert_eq!(compare_text("بـاب", "بت"), Ordering::Less);
        assert_eq!(compare_text("\u{200F}apple", "banana"), Ordering::Less);
        assert_eq!(compare_text("\u{200E}zebra", "apple"), Ordering::Greater);
        assert_eq!(compare_text("\u{061C}a", "b"), Ordering::Less);
        assert_eq!(compare_text("a\u{200C}b", "ac"), Ordering::Less);
        assert_eq!(compare_text("a\u{200D}b", "ac"), Ordering::Less);
    }

    #[test]
    fn primary_ties_keep_equality_unchanged() {
        assert_eq!(compare_text("ABC", "abc"), Ordering::Equal);
        assert_eq!(compare_text("باب", "بَاب"), Ordering::Less);
        assert_eq!(compare_text("12", "١٢"), Ordering::Less);
        assert_eq!(compare_text("a", "\u{200F}a"), Ordering::Less);
        let samples = [
            "",
            "abc",
            "ABC",
            "abd",
            "ab",
            "باب",
            "بَاب",
            "بِاب",
            "بـاب",
            "بيت",
            "١٢",
            "۱۲",
            "12",
            "\u{200F}12",
            "\u{200F}a",
            "a",
            "A\u{200C}",
            "a\u{200F}",
            "b",
            "Straße",
            "STRASSE",
            "ΣΑΣ",
            "σας",
            "İ",
            "i̇",
        ];
        let lowered = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<String>();
        for a in samples {
            for b in samples {
                let order = compare_text(a, b);
                assert_eq!(order.is_eq(), lowered(a) == lowered(b), "{a:?} vs {b:?}");
                assert_eq!(order, compare_text(b, a).reverse(), "{a:?} vs {b:?}");
                for c in samples {
                    if order.is_le() && compare_text(b, c).is_le() {
                        assert!(compare_text(a, c).is_le(), "{a:?} <= {b:?} <= {c:?}");
                    }
                }
            }
        }
    }

    /// Sorts `expected` from reversed and rotated starts and checks each comes back as `expected`.
    #[track_caller]
    fn assert_sorts_to(expected: &[&str]) {
        let mut reversed: Vec<&str> = expected.iter().rev().copied().collect();
        reversed.sort_by(|a, b| compare_text(a, b));
        assert_eq!(reversed, expected);
        let mut rotated: Vec<&str> = expected.to_vec();
        rotated.rotate_left(expected.len() / 2);
        rotated.sort_by(|a, b| compare_text(a, b));
        assert_eq!(rotated, expected);
    }

    // The expected orders below are Excel's, observed with Range.Sort, =SORT() and the `<`
    // operator in Excel 16.0 (build 20527, en-US). Strings Excel ranks equal are left out.

    #[test]
    fn excel_orders_a_letter_by_its_mark() {
        assert_sorts_to(&[
            "باب",
            "ب\u{0611}اب",
            "ب\u{0610}اب",
            "ب\u{0654}اب",
            "ب\u{064B}اب",
            "ب\u{064C}اب",
            "ب\u{064D}اب",
            "ب\u{064E}اب",
            "ب\u{064F}اب",
            "ب\u{0650}اب",
            "ب\u{0652}اب",
            "ب\u{0651}اب",
            "ب\u{0670}اب",
            "ب\u{065E}اب",
            "ب\u{061A}اب",
        ]);
        // Quranic marks are skipped by letter order like harakat (hamza sorts before alef).
        assert_eq!(compare_text("ب\u{0610}ء", "باب"), Ordering::Less);
        assert_eq!(compare_text("ب\u{06E1}ء", "باب"), Ordering::Less);
    }

    #[test]
    fn excel_compares_marks_letter_by_letter() {
        assert_sorts_to(&[
            "بت",
            "بت\u{064E}",
            "بت\u{064F}",
            "بت\u{0650}",
            "ب\u{064E}ت",
            "ب\u{064E}ت\u{064E}",
            "ب\u{064E}ت\u{064F}",
            "ب\u{064F}ت",
            "ب\u{064F}ت\u{064E}",
            "ب\u{0650}ت\u{0650}",
        ]);
        assert_sorts_to(&["مـحـمـد", "محم\u{0651}د", "م\u{064E}حمد", "م\u{064F}ح\u{064E}م\u{064E}\u{0651}د", "محمدي"]);
    }

    #[test]
    fn excel_weighs_marks_and_digit_scripts_by_position() {
        // A mark on an earlier letter outranks the digit script or letter after it, whatever the
        // code point of that next character.
        assert_sorts_to(&[
            "ب",
            "ب\u{064E}",
            "ب1",
            "ب١",
            "ب۱",
            "ب\u{064E}1",
            "ب\u{064E}١",
            "ب\u{064E}۱",
            "بa",
            "ب\u{064E}a",
            "با",
            "ب\u{064E}ا",
            "ب\u{067E}",
            "ب\u{064E}\u{067E}",
            "ب\u{06CC}",
            "ب\u{064E}\u{06CC}",
        ]);
        // And an earlier digit script outranks a later mark.
        assert_sorts_to(&["12", "1٢", "١2", "١٢", "1ب", "1ب\u{064E}", "1ب\u{0650}", "١ب", "١ب\u{064E}", "١ب\u{0650}", "۱ب", "۱ب\u{064E}"]);
        assert_sorts_to(&["ب1ب", "ب1ب\u{064E}", "ب١ب", "ب\u{064E}ب", "بب1", "بب١", "ب\u{064E}ب1"]);
    }

    #[test]
    fn excel_skips_invisible_format_characters() {
        for c in ['\u{00AD}', '\u{034F}', '\u{061C}', '\u{200C}', '\u{200D}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}']
            .into_iter()
            .chain(['\u{202C}', '\u{202D}', '\u{202E}', '\u{2060}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{FEFF}'])
        {
            let s = format!("{c}b");
            assert_eq!(compare_text(&s, "a"), Ordering::Greater, "{s:?}");
            assert_eq!(compare_text(&s, "ba"), Ordering::Less, "{s:?}");
            assert_eq!(compare_text(&format!("ب{c}\u{064E}اب"), "باب\u{064B}"), Ordering::Greater, "{c:?}");
        }
        // Not even as a tie-break: a leading mark doesn't push text past marked or other-script forms.
        assert_sorts_to(&["\u{200F}باب", "ب\u{064B}اب", "ب\u{064E}اب", "ب\u{0670}اب"]);
        assert_sorts_to(&["\u{200F}12", "١٢", "۱۲"]);
        assert_sorts_to(&["ب\u{200F}ب\u{064E}", "\u{200F}ب\u{064E}ب"]);
    }

    #[test]
    fn errors() {
        for e in CellError::ALL {
            assert_eq!(CellError::parse(e.as_str()), Some(e));
        }
        assert_eq!(CellError::parse("#div/0!"), Some(CellError::Div0));
    }

    #[test]
    fn numbers_compare_at_15_significant_digits() {
        let num = Value::Number;
        assert_eq!(compare(&num(0.1 + 0.2), &num(0.3)), Ordering::Equal);
        assert_eq!(compare(&num(1.1 * 3.0), &num(3.3)), Ordering::Equal);
        assert_eq!(compare(&num(1.0), &num(1.0 + 1e-16)), Ordering::Equal);
        assert_ne!(compare(&num(0.1 + 0.2), &num(0.3)), Ordering::Greater);
        assert_eq!(compare(&num(1.0), &num(1.00000000000001)), Ordering::Less);
        assert_eq!(compare(&num(1.0), &num(2.0)), Ordering::Less);
    }

    #[test]
    fn sort_orders_numbers_exactly() {
        let num = Value::Number;
        let e = 0.1 + 0.2;
        assert_eq!(sort_compare(&num(0.3), &num(e)), Ordering::Less);
        assert_eq!(sort_compare(&num(e), &num(0.3)), Ordering::Greater);
        assert_eq!(sort_compare(&num(100.0), &num(100.0 + 1e-14)), Ordering::Less);
        assert_eq!(sort_compare(&num(0.0), &num(-0.0)), Ordering::Equal);
        assert_eq!(sort_compare(&num(1.0), &Value::from("a")), Ordering::Less);
        // `=` keeps its 15-digit comparison.
        assert_eq!(compare(&num(0.3), &num(e)), Ordering::Equal);
    }

    #[test]
    fn arrays() -> Result<(), std::io::Error> {
        let a = Array::new(2, 2, vec![1.0.into(), 2.0.into(), 3.0.into(), 4.0.into()]).ok_or_else(|| std::io::Error::other("valid array"))?;
        assert_eq!(a.transpose().get(0, 1), Some(&Value::Number(3.0)));
        assert!(Array::new(2, 2, vec![]).is_none());
        let row = Array::row(vec![1.0.into(), 2.0.into()]);
        assert_eq!(row.get_broadcast(5, 1), Value::Number(2.0));
        Ok(())
    }
}
