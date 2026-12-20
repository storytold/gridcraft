//! GridCraft file formats: XLSX (transitional and strict) and CSV import/export, plus XLSB and ODS data import
//! and legacy Excel 97-2003 `.xls` (BIFF8) import, and password-encrypted workbooks (Agile and Standard encryption).
//!
//! Clean-room implementation from ECMA-376 / ISO/IEC 29500 and observed behaviour. All entry
//! points work on byte slices (no file system access), so the crate builds for WebAssembly.
//!
//! Reading is lenient: unsupported or broken optional parts are skipped and reported in
//! [`ReadReport::warnings`]; only a missing/invalid package or workbook part is an error. Hostile
//! input is bounded: decompressed parts are capped at 512 MB (1 GB per package), cells outside
//! Excel's grid are dropped and XML nesting is limited.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod array_formula;
mod chart;
mod chartex;
mod controls;
mod crypto;
mod csv;
mod drawing;
mod extlist;
mod feature_bags;
mod fmla;
mod ods;
mod omml;
mod package;
mod passthrough;
mod pivot;
mod pivot_model;
mod python_part;
mod read;
mod richdata;
mod sheet_read;
mod sheet_write;
mod styles;
mod tables;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
mod theme;
mod write;
mod xls;
mod xlsb;
mod xml;

#[cfg(test)]
mod tests;

use gridcraft_core::DateSystem;
use gridcraft_model::{CalcSettings, Workbook};

pub use crypto::{DecryptError, check_encryption, decrypt};
pub use csv::{MAX_CSV_BYTES, decode_text, read_csv, read_csv_with_report, write_csv, write_csv_limited, write_csv_with_min_columns, write_tsv};
pub use ods::read_ods;
pub use package::MAX_PART;
pub use passthrough::rebase_links;
pub use pivot_model::{
    ModelPivotColumn, ModelPivotDataType, ModelPivotFieldRef, ModelPivotFilter, ModelPivotLayout, ModelPivotMeasure, ModelPivotPartInfo,
    ModelPivotRelationship, ModelPivotReport, ModelPivotRow, ModelPivotRowKind, ModelPivotScalar, ModelPivotSpec, ModelPivotTable, ModelPivotValue,
    attach_model_pivot, attach_model_pivot_report, read_kept_model_pivots, read_model_pivots, write_model_pivot, write_model_pivot_report,
};
pub use xls::{read_xls, read_xls_with};
pub use xlsb::read_xlsb;

/// Errors from reading or writing files.
#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("the file is not a valid zip package: {0}")]
    Zip(String),
    #[error("the file contains invalid XML: {0}")]
    Xml(String),
    #[error("the file is not a valid spreadsheet: {0}")]
    Format(String),
    #[error("the file is too large: {0}")]
    TooLarge(String),
    /// Saving would silently lose a part the reader had to drop: the pass-through limit, the keep
    /// budget, a missing content type or a read error left the workbook without its data model.
    #[error(
        "the workbook's data model {part} was not kept ({reason}), so saving it would lose the model; raise the limit, or save a copy of the workbook without the model"
    )]
    DroppedPart { part: String, reason: String },
}

/// What a lenient read skipped or repaired.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadReport {
    pub warnings: Vec<String>,
    /// A CSV read: how many records the text has and the most fields one of them has, blank ones
    /// included, which a paste covers. The sheet's used range holds only the non-empty cells.
    pub records: u32,
    pub fields: u32,
    /// A CSV read: the text has records past a sheet's last row, or fields past its last column,
    /// which were left out.
    pub truncated: bool,
}

impl ReadReport {
    pub(crate) fn warn(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        if self.warnings.len() < 1000 && !self.warnings.contains(&m) {
            self.warnings.push(m);
        }
    }
}

/// Apply the workbook model's iteration limits and report changes to parsed numeric inputs.
fn import_iteration_limits(calc: &mut CalcSettings, iterations: Option<u32>, change: Option<f64>, report: &mut ReadReport) {
    if let Some(iterations) = iterations {
        calc.set_max_iterations(iterations);
        if calc.max_iterations != iterations {
            report.warn(format!("Maximum Iterations changed from {iterations} to {} on import.", calc.max_iterations));
        }
    }
    if let Some(change) = change.filter(|value| value.is_finite()) {
        calc.set_max_change(change);
        if calc.max_change != change {
            report.warn(format!("Maximum Change changed from {change} to {} on import.", calc.max_change));
        }
    }
}

/// What reading and writing formulas needs to know about worksheet functions. The function
/// library sits beside this crate (format crates depend only on core, formula and model), so the
/// caller supplies its answers; the engine passes the library's.
///
/// It decides how legacy formulas (saved without dynamic-array metadata) are read with Excel's
/// implicit `@`, and which formulas are saved with dynamic-array metadata.
#[derive(Clone, Copy, Debug)]
pub struct FunctionInfo {
    /// Whether `name` (upper case, without `_xlfn.`) is a built-in worksheet function rather than
    /// an add-in, VBA or LAMBDA function.
    pub is_builtin: fn(&str) -> bool,
    /// Whether parameter `i` of the built-in function `name` takes a single value, as opposed to
    /// a reference or array taken as a whole.
    pub is_scalar_arg: fn(&str, usize) -> bool,
}

impl Default for FunctionInfo {
    /// Without the function library: every name counts as built in, and this crate's table of
    /// reference- and array-taking parameters alone decides parameter types.
    fn default() -> Self {
        FunctionInfo { is_builtin: |_| true, is_scalar_arg: |_, _| true }
    }
}

/// Reads an `.xlsx` / `.xlsm` / `.xltx` / `.xltm` package (the workbook part is found through the
/// package relationships, so every main-part content type is accepted), with the default
/// [`FunctionInfo`].
pub fn read_xlsx(bytes: &[u8]) -> Result<(Workbook, ReadReport), IoError> {
    read::read_xlsx(bytes, ReadOptions::default())
}

/// Caller-supplied function facts for [`read_xlsx_with`]: both legacy-formula [`FunctionInfo`]
/// and Google Sheets export unwrap predicate (`#2871`).
#[derive(Clone, Copy, Default)]
pub struct ReadOptions<'a> {
    pub functions: FunctionInfo,
    pub known_function: Option<&'a dyn Fn(&str) -> bool>,
}

impl<'a> From<FunctionInfo> for ReadOptions<'a> {
    fn from(functions: FunctionInfo) -> Self {
        Self { functions, known_function: None }
    }
}

impl<'a> From<(FunctionInfo, &'a dyn Fn(&str) -> bool)> for ReadOptions<'a> {
    fn from((functions, known): (FunctionInfo, &'a dyn Fn(&str) -> bool)) -> Self {
        Self { functions, known_function: Some(known) }
    }
}

impl<'a, F: Fn(&str) -> bool> From<&'a F> for ReadOptions<'a> {
    fn from(known: &'a F) -> Self {
        Self { functions: FunctionInfo::default(), known_function: Some(known) }
    }
}

/// [`read_xlsx`] with caller-supplied function facts and/or Google Sheets export unwrap predicate (#2871).
pub fn read_xlsx_with<'a>(bytes: &[u8], opts: impl Into<ReadOptions<'a>>) -> Result<(Workbook, ReadReport), IoError> {
    read::read_xlsx(bytes, opts.into())
}

/// Opens `bytes` with the workbook reader and refuses (`IoError::DroppedPart`) when the reader
/// would drop the Data Model: a model above the preservation limit, an unreadable relationship
/// graph, a Strict workbook or a keep budget already spent on the preserved content. A caller
/// about to publish a rewritten package uses this so it cannot replace a model the workbook keeps
/// with one whose save the reader later refuses.
pub fn check_model_preservation(bytes: &[u8]) -> Result<(), IoError> {
    let (workbook, _) = read_xlsx(bytes)?;
    match workbook.dropped_model {
        Some(model) => Err(IoError::DroppedPart { part: model.name, reason: model.reason.to_string() }),
        None => Ok(()),
    }
}

/// The parts a workbook declares as its Data Model through workbook `powerPivotData`
/// relationships, resolved with the reader's package rules (relative to the workbook part, in the
/// Transitional or Strict relationship namespace). Empty when the workbook declares none.
///
/// A caller editing `xl/model/item.data` uses this to bind its edit to the part the workbook
/// actually names: a canonical entry can exist while the declared relationship points elsewhere.
pub fn check_rewrite_preservation(original: &[u8], rewritten: &[u8]) -> Result<(), IoError> {
    let (before, _) = read_xlsx(original)?;
    let (after, _) = read_xlsx(rewritten)?;
    if let Some(model) = after.dropped_model {
        return Err(IoError::DroppedPart { part: model.name, reason: model.reason.to_string() });
    }
    let before_kept = preserved_names(&before);
    let after_kept = preserved_names(&after);
    if let Some(missing) = before_kept.difference(&after_kept).next() {
        return Err(IoError::Format(format!("the rewritten workbook would no longer keep {missing}")));
    }
    Ok(())
}

/// The names of every part and unmodelled feature the reader kept for `wb`: its package/workbook
/// and sheet preserved parts, chart sheets and embedded-chart parts. Comparing this set before and
/// after a rewrite catches content a larger model pushed past the keep budget.
pub(crate) fn preserved_names(wb: &Workbook) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    let mut collect = |p: &gridcraft_model::Preserved| {
        names.extend(p.parts.iter().map(|part| part.name.to_ascii_lowercase()));
        if let Some(vml) = &p.vml {
            names.insert(vml.name.to_ascii_lowercase());
        }
        for chart in &p.charts {
            names.insert(format!("chart:{}", chart.part.to_ascii_lowercase()));
            names.extend(chart.parts.iter().map(|part| part.name.to_ascii_lowercase()));
        }
        names.extend(p.sheets.iter().map(|sheet| format!("chartsheet:{}", sheet.name.to_ascii_lowercase())));
    };
    if let Some(p) = wb.preserved.as_deref() {
        collect(p);
    }
    for sheet in &wb.sheets {
        if let Some(p) = sheet.preserved.as_deref() {
            collect(p);
        }
    }
    names
}

pub fn data_model_parts(bytes: &[u8]) -> Result<Vec<String>, IoError> {
    let mut pkg = package::Package::open(bytes)?;
    let root_rels = pkg.rels("")?;
    let wb_part = read::find_rel(&root_rels, "officeDocument").map(|r| r.target.clone()).unwrap_or_else(|| "xl/workbook.xml".into());
    let mut parts: Vec<String> = Vec::new();
    for rel in pkg.rels(&wb_part)? {
        if !rel.external && rel.kind.eq_ignore_ascii_case("powerPivotData") && !parts.iter().any(|part| part.eq_ignore_ascii_case(&rel.target)) {
            parts.push(rel.target);
        }
    }
    Ok(parts)
}

/// The part of a zip package that declares more than [`MAX_PART`] unpacked bytes, with that size:
/// what an [`IoError::TooLarge`] from reading the package is about when one part is too large.
pub fn oversized_part(bytes: &[u8]) -> Option<(String, u64)> {
    package::oversized_part(bytes)
}

/// Which member of the SpreadsheetML family a package is saved as. Only the content type of the
/// workbook part differs (ECMA-376 Part 1 Workbook part; MS-OI29500 adds the macro-enabled types).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum XlsxKind {
    /// `.xlsx`
    #[default]
    Workbook,
    /// `.xlsm`
    MacroWorkbook,
    /// `.xltx`
    Template,
    /// `.xltm`
    MacroTemplate,
}

impl XlsxKind {
    /// The kind a file name's extension asks for; anything else is a plain workbook.
    pub fn from_path(path: &str) -> XlsxKind {
        let ext = std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
        match ext.as_str() {
            "xlsm" => XlsxKind::MacroWorkbook,
            "xltx" => XlsxKind::Template,
            "xltm" => XlsxKind::MacroTemplate,
            _ => XlsxKind::Workbook,
        }
    }

    /// Content type of `/xl/workbook.xml`.
    pub fn main_content_type(self) -> &'static str {
        match self {
            XlsxKind::Workbook => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
            XlsxKind::MacroWorkbook => "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
            XlsxKind::Template => "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
            XlsxKind::MacroTemplate => "application/vnd.ms-excel.template.macroEnabled.main+xml",
        }
    }

    /// Whether this kind may carry a VBA project (`.xlsm`, `.xltm`).
    pub fn is_macro_enabled(self) -> bool {
        matches!(self, XlsxKind::MacroWorkbook | XlsxKind::MacroTemplate)
    }
}

/// Writes a workbook as an `.xlsx` package, or as an `.xlsm` one when it holds a VBA project,
/// with the default [`FunctionInfo`].
pub fn write_xlsx(wb: &Workbook) -> Result<Vec<u8>, IoError> {
    let kind = if wb.vba_project.is_some() { XlsxKind::MacroWorkbook } else { XlsxKind::Workbook };
    write::write_xlsx(wb, kind, FunctionInfo::default())
}

/// Writes a workbook as the given member of the `.xlsx` family, with the default [`FunctionInfo`].
pub fn write_xlsx_as(wb: &Workbook, kind: XlsxKind) -> Result<Vec<u8>, IoError> {
    write::write_xlsx(wb, kind, FunctionInfo::default())
}

/// [`write_xlsx_as`] with the function library's facts.
pub fn write_xlsx_with(wb: &Workbook, kind: XlsxKind, functions: FunctionInfo) -> Result<Vec<u8>, IoError> {
    write::write_xlsx(wb, kind, functions)
}

/// [`write_xlsx`] plus the kept-part source → written name mapping, for callers checking that a
/// rewrite retains content the writer renamed.
pub(crate) fn write_xlsx_with_kept_names(wb: &Workbook) -> Result<(Vec<u8>, std::collections::HashMap<String, String>), IoError> {
    let kind = if wb.vba_project.is_some() { XlsxKind::MacroWorkbook } else { XlsxKind::Workbook };
    write::write_xlsx_with_kept_names(wb, kind, None, FunctionInfo::default())
}

/// Writes a workbook as the given member of the `.xlsx` family for the file `book_name` (a bare
/// file name, used for the workbook in a PivotChart's link to its PivotTable).
pub fn write_xlsx_named(wb: &Workbook, kind: XlsxKind, book_name: &str) -> Result<Vec<u8>, IoError> {
    write::write_xlsx_named(wb, kind, Some(book_name))
}

/// Writes a workbook with caller-supplied function facts and file name.
pub fn write_xlsx_named_with(wb: &Workbook, kind: XlsxKind, book_name: &str, functions: FunctionInfo) -> Result<Vec<u8>, IoError> {
    write::write_xlsx_named_with(wb, kind, Some(book_name), functions)
}

/// CSV import options.
#[derive(Clone, Debug, PartialEq)]
pub struct CsvOptions {
    /// Field separator; `0` auto-detects comma, semicolon or tab.
    pub delimiter: u8,
    pub quote: u8,
    pub date_system: DateSystem,
    /// Interpret fields like typed input (numbers, dates, booleans…); otherwise keep text.
    pub parse_values: bool,
    /// Refuse (with [`IoError::TooLarge`], while reading) a file whose used range, from its first to
    /// its last non-empty cell, would pass this many cells; `None` for no limit.
    pub max_used_cells: Option<u64>,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions { delimiter: b',', quote: b'"', date_system: DateSystem::D1900, parse_values: true, max_used_cells: None }
    }
}

/// A file format guessed from content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xlsx,
    Xlsb,
    Ods,
    Csv,
    /// A password-protected (encrypted) workbook: a compound file with an `EncryptedPackage`.
    Encrypted,
    /// An Excel 97-2003 `.xls` workbook: a compound file with a `Workbook` (or BIFF5 `Book`) stream.
    Xls,
    /// Another compound (CFB/OLE2) file: a legacy Office binary that isn't an Excel workbook.
    LegacyBinary,
    Unknown,
}

/// Guesses the format from content: ODS mimetype, XLSB package content types, other ZIP packages as XLSX, text as CSV.
pub fn sniff(bytes: &[u8]) -> Format {
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") || bytes.starts_with(b"PK\x07\x08") {
        return if ods::has_mimetype(bytes) {
            Format::Ods
        } else if xlsb::is_xlsb(bytes) {
            Format::Xlsb
        } else {
            Format::Xlsx
        };
    }
    // CFB/OLE2 compound file: a password-protected workbook when it holds an encryption
    // stream, an Excel 97-2003 workbook when it holds a workbook stream, otherwise another
    // legacy binary (.doc…).
    if bytes.starts_with(&craft_cfb::SIGNATURE) {
        return if crypto::is_encrypted(bytes) {
            Format::Encrypted
        } else if xls::is_xls(bytes) {
            Format::Xls
        } else {
            Format::LegacyBinary
        };
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) || bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Format::Csv;
    }
    if bytes.is_empty() {
        return Format::Unknown;
    }
    let head = bytes.get(..bytes.len().min(4096)).unwrap_or(bytes);
    // Binary files (old .xls, images…) contain NULs and many control characters.
    let control = head.iter().filter(|&&b| b < 0x09 || (0x0E..0x20).contains(&b) || b == 0x7F).count();
    if head.contains(&0) || control * 20 > head.len() {
        return Format::Unknown;
    }
    Format::Csv
}
