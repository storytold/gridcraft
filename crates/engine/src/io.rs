//! Opening and saving files: XLSX, legacy XLS import, XLSB and ODS data import, SYLK import, CSV/TSV, JSON (debug), HTML export.

use std::fmt::Write as _;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{CalcSettings, LineIndex, Sheet, Workbook};

use crate::{EngineError, Result};

mod sylk;

/// The function library's answers to what the XLSX and XLS readers and the XLSX writer need to know about functions
/// (which names are built in, which parameters take a single value).
pub const XLSX_FUNCTIONS: gridcraft_xlsx::FunctionInfo = gridcraft_xlsx::FunctionInfo {
    is_builtin: |name| gridcraft_functions::lookup(name).is_some(),
    is_scalar_arg: |name, i| gridcraft_functions::lookup(name).is_none_or(|s| s.is_scalar_arg(i)),
};

/// File formats GridCraft reads or writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Xlsx,
    /// Excel 97-2003 workbook (import only).
    Xls,
    Xlsb,
    Ods,
    Csv,
    Tsv,
    /// Formatted text: the sheet laid out in columns of characters.
    Prn,
    Json,
    Html,
    /// SYLK symbolic link text (import only).
    Sylk,
}

/// How a text file (CSV, TSV, TXT, PRN) is read.
#[derive(Clone, Debug, Default)]
pub struct TextOpen {
    pub split: TextSplit,
    /// The reader's other settings; `split` decides `delimiter` and `whole_lines`.
    pub options: gridcraft_xlsx::CsvOptions,
}

impl TextOpen {
    /// Every field as the text it holds, if `as_text`; otherwise read as typed.
    fn as_text(as_text: bool) -> TextOpen {
        TextOpen { options: gridcraft_xlsx::CsvOptions { parse_values: !as_text, ..Default::default() }, ..Default::default() }
    }
}

/// How the lines of a text file split into fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextSplit {
    /// By the file's extension: tabs for `.txt`, `.tsv` and `.tab`, whole lines for `.prn`,
    /// otherwise detected.
    #[default]
    ByKind,
    /// At a `sep=` line's delimiter, else the one [`guess_separator`] picks.
    Detect,
    At(u8),
    /// Each line in one cell.
    Lines,
}

impl FileKind {
    pub fn from_path(path: &str) -> Option<FileKind> {
        let ext = std::path::Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "xlsx" | "xlsm" | "xltx" | "xltm" => FileKind::Xlsx,
            "xls" | "xlt" => FileKind::Xls,
            "xlsb" => FileKind::Xlsb,
            "ods" => FileKind::Ods,
            "csv" => FileKind::Csv,
            "tsv" | "tab" | "txt" => FileKind::Tsv,
            "prn" => FileKind::Prn,
            ext if craft_gridcraft_format::is_extension(ext) => FileKind::Json,
            "html" | "htm" => FileKind::Html,
            "slk" => FileKind::Sylk,
            _ => return None,
        })
    }
}

/// The error for an encrypted workbook opened without a password contains this. The interface
/// asks for the password when it sees it; programmatic callers pass `password` instead.
pub const PASSWORD_REQUIRED: &str = "is password-protected. Enter its password to open it.";
/// The error for a workbook with a password to modify, opened with neither that password
/// (`modifyPassword`) nor `readOnly`, contains this. The interface asks for the password or a
/// read-only open when it sees it.
pub const MODIFY_PASSWORD_REQUIRED: &str = "is reserved by its author. Enter the password to modify it, or open it read-only.";
/// The error for a wrong password contains this.
pub const WRONG_PASSWORD: &str = "The password is incorrect.";
/// The first open warning of a workbook decrypted with its password.
pub const DECRYPTED_NOTICE: &str = "This workbook was password-protected. GridCraft saves it without the password.";

/// How the open warning about Google Sheets formulas that kept their saved values begins.
pub use gridcraft_xlsx::GOOGLE_SHEETS_ADVISORY_PREFIX;

/// Parses a file's bytes into a workbook. `name` picks the format by extension when the bytes
/// don't say. An encrypted workbook needs [`open_bytes_with_password`].
pub fn open_bytes(name: &str, bytes: &[u8]) -> Result<(Workbook, Vec<String>)> {
    open_bytes_with_password(name, bytes, None)
}

/// [`open_bytes`], first decrypting a password-protected workbook with `password`. Errors never
/// quote the password.
pub fn open_bytes_with_password(name: &str, bytes: &[u8], password: Option<&str>) -> Result<(Workbook, Vec<String>)> {
    open_bytes_with(name, bytes, password, false)
}

/// [`open_bytes_with_password`], and with `csv_as_text` a CSV/TSV/TXT file keeps every field as
/// the text it holds, with no number, date or boolean conversion (identifiers such as GTINs, SKUs
/// and ZIP codes survive). It does not apply to other formats.
pub fn open_bytes_with(name: &str, bytes: &[u8], password: Option<&str>, csv_as_text: bool) -> Result<(Workbook, Vec<String>)> {
    open_bytes_text(name, bytes, password, &TextOpen::as_text(csv_as_text))
}

/// [`open_bytes_with_password`], reading a text file as `text` says. It does not apply to other
/// formats; a web page's table only takes whether fields stay text.
pub fn open_bytes_text(name: &str, bytes: &[u8], password: Option<&str>, text: &TextOpen) -> Result<(Workbook, Vec<String>)> {
    if gridcraft_xlsx::sniff(bytes) != gridcraft_xlsx::Format::Encrypted {
        let (mut wb, warnings) = open_plain(name, bytes, text)?;
        fit_imported_rows(&mut wb);
        return Ok((wb, warnings));
    }
    // A scheme no password opens is said straight away, rather than after asking for one.
    let decrypt_error = |e: gridcraft_xlsx::DecryptError| EngineError::Other(decrypt_message(name, e));
    let Some(password) = password else {
        gridcraft_xlsx::check_encryption(bytes).map_err(decrypt_error)?;
        return Err(EngineError::Other(format!("'{name}' {PASSWORD_REQUIRED}")));
    };
    let plain = gridcraft_xlsx::decrypt(bytes, password).map_err(decrypt_error)?;
    if gridcraft_xlsx::sniff(&plain) == gridcraft_xlsx::Format::Encrypted {
        return Err(EngineError::Other(format!("We can't open '{name}': the encrypted file is damaged (it holds another encrypted file).")));
    }
    let (mut wb, mut warnings) = open_plain(name, &plain, text)?;
    fit_imported_rows(&mut wb);
    warnings.insert(0, DECRYPTED_NOTICE.into());
    Ok((wb, warnings))
}

/// Excel auto-fits rows to their tallest font when opening a file: rows without a user-set
/// height grow to fit their content. Rows the file made taller keep their height — our
/// line-height estimate can differ from Excel's, and shrinking files that already look
/// right would be a visible regression. Custom-height rows are left alone entirely.
fn fit_imported_rows(wb: &mut Workbook) {
    // The whole pass shares one budget of merge comparisons: later sheets keep their heights once it is spent.
    let mut left = crate::cmd::MERGE_FIT_WORK;
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheet(si) else { continue };
        let mut rows: Vec<u32> = sh.cells.iter().map(|(c, _)| c.row).collect();
        rows.sort_unstable();
        rows.dedup();
        // One sweep over the sheet's merges for all of its rows, in ascending order.
        let mut sweep = crate::cmd::MergeSweep::new(left);
        for row in rows {
            let before = wb.sheet(si).and_then(|sh| sh.rows.get(&row)).and_then(|i| i.size);
            crate::cmd::fit_row_height(wb, si, row, &mut sweep);
            let Some(before) = before else { continue };
            let after = wb.sheet(si).and_then(|sh| sh.rows.get(&row)).and_then(|i| i.size);
            if after.is_none_or(|a| before > a + 0.5)
                && let Some(sh) = wb.sheet_mut(si)
            {
                sh.rows.entry(row).or_default().size = Some(before);
            }
        }
        left = sweep.left();
    }
}

/// What to tell the user when an encrypted workbook can't be decrypted. Never quotes the password.
fn decrypt_message(name: &str, e: gridcraft_xlsx::DecryptError) -> String {
    match e {
        gridcraft_xlsx::DecryptError::WrongPassword => format!("{WRONG_PASSWORD} Check that Caps Lock is off and try again."),
        gridcraft_xlsx::DecryptError::Unsupported(scheme) => {
            format!("'{name}' uses {scheme} encryption, which GridCraft can't open yet. Remove the password in Excel and try again.")
        }
        gridcraft_xlsx::DecryptError::Malformed(detail) => format!("We can't open '{name}': the encrypted file is damaged ({detail})."),
    }
}

/// Parses bytes that aren't encrypted, then takes the workbook's macros, and the button actions
/// xlsx has no place for, out of their hidden names, and adopts the Python cells they hold (see
/// [`adopt_python`]) within the limits of [`enforce_python_limits`].
fn open_plain(name: &str, bytes: &[u8], text: &TextOpen) -> Result<(Workbook, Vec<String>)> {
    let (mut wb, mut warnings) = read_plain(name, bytes, text)?;
    warnings.extend(crate::macros::load(&mut wb));
    crate::cmd::controls::load_action_names(&mut wb);
    warnings.extend(adopt_python(&mut wb));
    warnings.extend(enforce_python_limits(&mut wb));
    crate::cmd::data::migrate_loaded_autofilters(&mut wb);
    Ok((wb, warnings))
}

/// The most result cells [`adopt_python`] rebuilds from a file's cached spills, over all its
/// Python cells (each one is also limited to [`gridcraft_model::python::MAX_RESULT_CELLS`]).
pub const MAX_ADOPTED_RESULT_CELLS: u64 = 4_000_000;

/// Python cells from a file: a cell whose formula is `PY("…",0|1)` (a format that kept it as a
/// formula) becomes a Python cell, and a Python cell whose spilled values the file cached gets
/// them back as its result, so it shows them until it runs again. Results are rebuilt for at most
/// [`MAX_ADOPTED_RESULT_CELLS`] cells in all; the rest keep only their own cached value, and the
/// values they spilled stay as plain values. Returns the warnings.
pub fn adopt_python(wb: &mut Workbook) -> Vec<String> {
    let mut budget = MAX_ADOPTED_RESULT_CELLS;
    let mut skipped = 0usize;
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheets.get(si) else { continue };
        let formulas: Vec<(CellRef, gridcraft_model::PyCode)> = sh
            .cells
            .iter()
            .filter_map(|(c, cell)| cell.formula.as_ref().and_then(|f| gridcraft_model::PyCode::from_formula(&f.text)).map(|p| (c, p)))
            .collect();
        let max = gridcraft_model::python::MAX_RESULT_CELLS as u64;
        let spills: Vec<(CellRef, RangeRef)> = sh
            .spill_ranges
            .iter()
            .filter(|(a, r)| r.count() <= max && sh.cell(**a).and_then(|c| c.py.as_ref()).is_some_and(|p| p.output.is_none()))
            .map(|(a, r)| (*a, *r))
            .collect();
        if formulas.is_empty() && spills.is_empty() {
            continue;
        }
        let Some(sh) = wb.sheet_mut(si) else { continue };
        for (c, py) in formulas {
            if let Some(cell) = sh.cells.get_mut(c) {
                cell.formula = None;
                cell.py = Some(std::sync::Arc::new(py));
            }
        }
        for (anchor, range) in spills {
            let Some(left) = budget.checked_sub(range.count()) else {
                skipped += 1;
                // The cell keeps only its own value; the values it spilled stay as plain values, so
                // nothing shows as a spill that no result holds, and nothing the file showed is lost.
                sh.settle_spill(anchor);
                continue;
            };
            budget = left;
            let data: Vec<gridcraft_core::Value> =
                range.iter().map(|c| if c == anchor { sh.cell(c).map(|x| x.value.clone()).unwrap_or_default() } else { sh.value(c) }).collect();
            let Some(array) = gridcraft_core::Array::new(range.height() as usize, range.width() as usize, data) else { continue };
            if let Some(py) = sh.cells.get_mut(anchor).and_then(|x| x.py.as_mut()) {
                std::sync::Arc::make_mut(py).output =
                    Some(gridcraft_model::PyOutput { value: array.into(), type_name: "list".into(), preview: String::new(), convertible: true });
            }
        }
    }
    if skipped == 0 {
        return Vec::new();
    }
    vec![format!(
        "The file's Python results are larger than {MAX_ADOPTED_RESULT_CELLS} cells in all, so {skipped} Python cell(s) have no result until they run again; the values they spilled were kept as plain values."
    )]
}

/// A file is somebody else's work: a Python cell whose code doesn't fit in Excel's
/// 8,192-character formula keeps only its cached value, and a kept result that is not a
/// well-formed array of at most [`gridcraft_model::python::MAX_RESULT_CELLS`] cells is dropped
/// (the cell keeps its value). Either way the values the cell spilled stay as plain values
/// ([`gridcraft_model::Sheet::settle_spill`]). Returns the warnings.
pub fn enforce_python_limits(wb: &mut Workbook) -> Vec<String> {
    let mut long = Vec::new();
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheets.get(si) else { continue };
        let mut over = Vec::new();
        let mut bad_output = Vec::new();
        for (c, cell) in sh.cells.iter() {
            let Some(py) = &cell.py else { continue };
            if !py.fits() {
                long.push(format!("{}!{}", sh.name, c.a1()));
                over.push(c);
            } else if py.output.as_ref().is_some_and(|o| !sane_python_output(&o.value)) {
                bad_output.push(c);
            }
        }
        if over.is_empty() && bad_output.is_empty() {
            continue;
        }
        let dropped: Vec<CellRef> = over.iter().chain(&bad_output).copied().collect();
        let Some(sh) = wb.sheet_mut(si) else { continue };
        for c in over {
            if let Some(cell) = sh.cells.get_mut(c) {
                cell.py = None;
            }
        }
        for c in bad_output {
            if let Some(py) = sh.cells.get_mut(c).and_then(|x| x.py.as_mut()) {
                std::sync::Arc::make_mut(py).output = None;
            }
        }
        // A dropped result (or code dropped to its value) leaves the values it spilled as plain
        // values, as the file showed them, with no live spill.
        for c in dropped {
            sh.settle_spill(c);
        }
    }
    let Some(first) = long.first() else { return vec![] };
    let more = if long.len() > 1 { format!(" (and {} more)", long.len() - 1) } else { String::new() };
    vec![format!(
        "A Python cell's code is longer than Excel's {}-character formula limit, so {first}{more} kept only its last calculated value.",
        gridcraft_model::python::MAX_FORMULA_CHARS
    )]
}

/// A Python result a file may hold: a scalar, or an array whose size matches its data and has at
/// most [`gridcraft_model::python::MAX_RESULT_CELLS`] cells.
fn sane_python_output(v: &gridcraft_core::Value) -> bool {
    v.is_well_formed()
        && match v {
            gridcraft_core::Value::Array(a) => a.data.len() <= gridcraft_model::python::MAX_RESULT_CELLS,
            _ => true,
        }
}

/// A JSON workbook keeps cell values as written, and an array in one may not hold the
/// `rows × cols` values that indexing assumes (#2160). Like Excel repairing a damaged file, the
/// open goes on: such a value is dropped, so the cell is empty until its formula, if it has one,
/// calculates again (opening recalculates). Python results are checked by
/// [`enforce_python_limits`]. Runs before anything reads the cells. Returns the warnings.
fn drop_damaged_values(wb: &mut Workbook) -> Vec<String> {
    let mut damaged = Vec::new();
    let mut with_formula = 0usize;
    for si in 0..wb.sheets.len() {
        let Some(sh) = wb.sheets.get(si) else { continue };
        let cells: Vec<CellRef> = sh.cells.iter().filter(|(_, cell)| !cell.value.is_well_formed()).map(|(c, _)| c).collect();
        if cells.is_empty() {
            continue;
        }
        let name = sh.name.clone();
        let Some(sh) = wb.sheet_mut(si) else { continue };
        for c in cells {
            if let Some(cell) = sh.cells.get_mut(c) {
                cell.value = gridcraft_core::Value::Empty;
                if cell.formula.is_some() {
                    with_formula += 1;
                }
            }
            damaged.push(format!("{name}!{}", c.a1()));
        }
    }
    let Some(first) = damaged.first() else { return vec![] };
    let more = if damaged.len() > 1 { format!(" (and {} more)", damaged.len() - 1) } else { String::new() };
    // Only a cell with a formula gets its value back; a constant's value is gone.
    let tail = match with_formula {
        0 => "",
        n if n == damaged.len() => "; a formula there calculates it again",
        _ => "; the cells with a formula calculate theirs again",
    };
    vec![format!("The value saved in {first}{more} was damaged, so it was dropped{tail}.")]
}

/// Parses bytes that aren't encrypted, as they are.
fn read_plain(name: &str, bytes: &[u8], text: &TextOpen) -> Result<(Workbook, Vec<String>)> {
    let kind = FileKind::from_path(name);
    let sniffed = gridcraft_xlsx::sniff(bytes);
    if sniffed == gridcraft_xlsx::Format::Xls {
        let (wb, report) =
            gridcraft_xlsx::read_xls_with(bytes, XLSX_FUNCTIONS).map_err(|e| EngineError::Other(format!("We can't open '{name}': {e}")))?;
        return Ok((wb, report.warnings));
    }
    if sniffed == gridcraft_xlsx::Format::LegacyBinary {
        return Err(EngineError::Other(format!(
            "'{name}' is a legacy binary file but not an Excel workbook (no workbook stream). GridCraft can't open it."
        )));
    }
    // Content wins over the extension: an ODS or XLSB package is imported as what it is,
    // whatever it is called; the extension only decides when the bytes don't say.
    let import = match sniffed {
        gridcraft_xlsx::Format::Ods => Some(FileKind::Ods),
        gridcraft_xlsx::Format::Xlsb => Some(FileKind::Xlsb),
        // An XLSX package is never read as ODS/XLSB just because of its name.
        gridcraft_xlsx::Format::Xlsx => None,
        _ => kind.filter(|k| matches!(k, FileKind::Ods | FileKind::Xlsb)),
    };
    if let Some(import) = import {
        let read = if import == FileKind::Ods { gridcraft_xlsx::read_ods } else { gridcraft_xlsx::read_xlsb };
        let (wb, report) = read(bytes).map_err(|e| EngineError::Other(format!("We can't import '{name}': {e}")))?;
        return Ok((wb, report.warnings));
    }
    // Text named `.xlsx` is read as text.
    if sniffed == gridcraft_xlsx::Format::Xlsx || (kind == Some(FileKind::Xlsx) && sniffed != gridcraft_xlsx::Format::Csv) {
        // Google Sheets' export wrapper is read as the formula inside when GridCraft calculates it (#2871).
        let (wb, report) = gridcraft_xlsx::read_xlsx_with(bytes, (XLSX_FUNCTIONS, &gridcraft_calc::is_known_function as &dyn Fn(&str) -> bool))
            .map_err(|e| {
                EngineError::Other(match (&e, gridcraft_xlsx::oversized_part(bytes)) {
                    (gridcraft_xlsx::IoError::TooLarge(_), Some((part, size))) => part_too_large_message(name, &part, size),
                    _ => format!("We can't open '{name}': {e}"),
                })
            })?;
        return Ok((wb, report.warnings));
    }
    if let Some(read) = read_html_table(name, kind, bytes, !text.options.parse_values) {
        return read;
    }
    match kind {
        Some(FileKind::Json) => {
            let mut wb: Workbook = craft_gridcraft_format::read(bytes).map_err(|e| EngineError::Other(e.to_string()))?;
            wb.styles.rebuild_index();
            let chart_sheets_unreadable = wb.preserved.as_ref().is_some_and(|p| p.chart_sheets_unreadable);
            if chart_sheets_unreadable {
                wb.preserved = None;
            }
            if wb.sheets.is_empty() {
                // The file's macros are read after this (`macros::load`), so they come along, and
                // so do its text defaults: a save would otherwise lose them.
                let macros = std::mem::take(&mut wb.macros_read);
                let text_defaults = std::mem::take(&mut wb.text_defaults);
                wb = Workbook::new();
                wb.macros_read = macros;
                wb.text_defaults = text_defaults;
            }
            // The file's band placement and cell count are derived state: rebuild them from the
            // cells themselves, dropping what is outside the sheet grid (#1008).
            let dropped: usize = wb.sheets.iter_mut().map(|sh| std::sync::Arc::make_mut(sh).cells.rebuild()).sum();
            let mut warnings = Vec::new();
            if chart_sheets_unreadable {
                warnings.push(format!(
                    "{name}: its chart sheets are damaged or from a newer version of GridCraft and were left out. Saving over this file removes them."
                ));
            }
            if dropped > 0 {
                warnings.push(format!("{name}: {dropped} cells outside the 1,048,576 × 16,384 grid were dropped"));
            }
            warnings.extend(drop_damaged_values(&mut wb));
            normalize_json_calculation_settings(name, &mut wb.calc, &mut warnings);
            Ok((wb, warnings))
        }
        Some(FileKind::Sylk) => {
            let (mut wb, warnings) = sylk::read(name, bytes)?;
            rename_first_sheet(&mut wb, name);
            Ok((wb, warnings))
        }
        Some(FileKind::Tsv) => {
            let (mut wb, report) = read_text(kind, bytes, text)?;
            // Tab is what makes it a .tsv/.txt; saved as .csv it gets the CSV default. Another
            // delimiter it was split at stays, if a `sep=` line can name it (a space can't).
            wb.csv_delimiter = wb.csv_delimiter.filter(u8::is_ascii_graphic);
            rename_first_sheet(&mut wb, name);
            Ok((wb, report.warnings))
        }
        _ => {
            let (mut wb, report) = read_text(kind, bytes, text)?;
            wb.csv_delimiter = wb.csv_delimiter.filter(|&d| d == b'\t' || d.is_ascii_graphic());
            if let Some(sh) = wb.sheet_mut(0)
                && report.fields > sh.used_range().map_or(1, |range| range.end.col + 1)
            {
                sh.csv_min_columns = report.fields;
            }
            rename_first_sheet(&mut wb, name);
            let mut warnings = report.warnings;
            // Text under an Excel package name is a truncated, unsynced or misnamed file far more
            // often than a CSV; it still opens as text, but says so (#3975).
            if kind == Some(FileKind::Xlsx) {
                warnings.insert(0, format!("'{name}' isn't a valid .xlsx package (it is not a ZIP file), so it was read as plain text."));
            }
            Ok((wb, warnings))
        }
    }
}

/// Reads a text file of `kind` with the CSV reader and the settings in `text`.
fn read_text(kind: Option<FileKind>, bytes: &[u8], text: &TextOpen) -> Result<(Workbook, gridcraft_xlsx::ReadReport)> {
    let split = match (text.split, kind) {
        (TextSplit::ByKind, Some(FileKind::Tsv)) => TextSplit::At(b'\t'),
        (TextSplit::ByKind, Some(FileKind::Prn)) => TextSplit::Lines,
        (split, _) => split,
    };
    let opts = gridcraft_xlsx::CsvOptions {
        delimiter: if let TextSplit::At(d) = split { d } else { 0 },
        whole_lines: split == TextSplit::Lines,
        ..text.options.clone()
    };
    gridcraft_xlsx::read_csv_with_report(bytes, &opts).map_err(|e| EngineError::Other(e.to_string()))
}

/// The most of a file the text import preview reads.
pub const PREVIEW_BYTES: usize = 1 << 20;
/// The most columns the text import preview returns.
const PREVIEW_COLS: u32 = 100;

/// The first rows of a text file as [`open_bytes_text`] would read them.
pub struct TextPreview {
    /// The text each cell shows in the preview's region, up to the row's last value.
    pub rows: Vec<Vec<String>>,
    /// The delimiter the lines were split at, when the reader kept one.
    pub delimiter: Option<char>,
    pub warnings: Vec<String>,
}

/// Previews at most `rows` rows of the text file `name` from its first bytes.
pub fn preview_text(name: &str, head: &[u8], text: &TextOpen, rows: u32, region: &'static gridcraft_core::Region) -> Result<TextPreview> {
    let (mut wb, report) = read_text(FileKind::from_path(name), head, text)?;
    wb.region = region;
    let mut out = Vec::new();
    if let Some((sh, used)) = wb.sheet(0).and_then(|sh| Some((sh, sh.used_range()?))) {
        for row in 0..=used.end.row.min(rows.saturating_sub(1)) {
            let mut cells: Vec<String> =
                (0..=used.end.col.min(PREVIEW_COLS - 1)).map(|col| crate::display::cell_text(&wb, sh, CellRef::new(row, col))).collect();
            cells.truncate(cells.iter().rposition(|t| !t.is_empty()).map_or(0, |last| last + 1));
            out.push(cells);
        }
    }
    Ok(TextPreview { rows: out, delimiter: wb.csv_delimiter.map(char::from), warnings: report.warnings })
}

fn normalize_json_calculation_settings(name: &str, calc: &mut CalcSettings, warnings: &mut Vec<String>) {
    let iterations = calc.max_iterations;
    calc.set_max_iterations(iterations);
    if calc.max_iterations != iterations {
        warnings.push(format!("{name}: Maximum Iterations changed from {iterations} to {} on import.", calc.max_iterations));
    }

    let change = calc.max_change;
    calc.set_max_change(change);
    if calc.max_change != change {
        warnings.push(format!("{name}: Maximum Change changed from {change} to {} on import.", calc.max_change));
    }
}

/// What to tell the user when one part of an XLSX package unpacks to more than the reader's
/// per-part limit: the sizes, why the limit is there, and what gets the data in. The limit is
/// per part, so smaller sheets fit; the shared strings are one part for every sheet, so only a
/// CSV, which has no parts, helps there.
fn part_too_large_message(name: &str, part: &str, size: u64) -> String {
    let limit = gridcraft_xlsx::MAX_PART >> 20;
    let mb = size >> 20;
    let size = if mb > limit { format!("{mb} MB") } else { format!("more than {limit} MB") };
    let remedy = if part.contains("worksheets/") {
        "To open it, split the data across several sheets, since the limit applies to each part, or save the sheet as CSV, which keeps only its values."
    } else {
        "To open it, save the data as CSV, which keeps only its values."
    };
    format!(
        "We can't open '{name}': its part {part} unpacks to {size}, over GridCraft's limit of {limit} MB for one part \
         (a guard against damaged or malicious files). {remedy}"
    )
}

/// How much of a text file is read to tell whether it is a web page.
const HTML_SNIFF_BYTES: usize = 64 << 10;

/// A web page that holds a table, whatever its extension: a web app's "Export to Excel" is often
/// HTML saved as `.xls` (#3166). Excel opens its table as a sheet (after warning that the format
/// and extension don't match): the cells read like typed input (or as text with `csv_as_text`),
/// header cells (`<th>`) are bold and centred, and the sheet takes the name the page gives it
/// (`<x:Name>`) or the file's. `None` when the bytes aren't such a page.
fn read_html_table(name: &str, kind: Option<FileKind>, bytes: &[u8], csv_as_text: bool) -> Option<Result<(Workbook, Vec<String>)>> {
    // Every other text file (CSV, TSV, JSON) passes through here: look at the start only, and decode
    // the whole file once it is known to be a page within the size a text import takes.
    if matches!(kind, Some(FileKind::Json)) || bytes.len() > gridcraft_xlsx::MAX_CSV_BYTES {
        return None;
    }
    let start = gridcraft_xlsx::decode_text(bytes.get(..HTML_SNIFF_BYTES).unwrap_or(bytes));
    // Comments an exporter writes before the page (`<!-- ... -->`) don't make it something else.
    let mut rest = start.trim_start_matches('\u{feff}').trim_start();
    while let Some(after) = rest.strip_prefix("<!--") {
        match after.find("-->").and_then(|end| after.get(end + 3..)) {
            Some(more) => rest = more.trim_start(),
            None => break,
        }
    }
    let head: String = rest.chars().take(16).collect::<String>().to_ascii_lowercase();
    if !["<!doctype html", "<html", "<table", "<head", "<body", "<meta"].iter().any(|t| head.starts_with(t)) {
        return None;
    }
    // A BOM wins over a declaration. Keep the existing plain-text fallback for unlabelled
    // pages and unknown charsets.
    let encoding = if encoding_rs::Encoding::for_bom(bytes).is_none() {
        craft_html::declared_charset(bytes).and_then(|label| encoding_rs::Encoding::for_label_no_replacement(label.as_bytes()))
    } else {
        None
    };
    // A stale declaration must not replace recoverable text with U+FFFD.
    let text = encoding
        .and_then(|encoding| {
            // The HTML prescan treats a UTF-16 declaration without a BOM as UTF-8.
            let encoding = if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE { encoding_rs::UTF_8 } else { encoding };
            encoding.decode_without_bom_handling_and_without_replacement(bytes)
        })
        .map_or_else(|| gridcraft_xlsx::decode_text(bytes), std::borrow::Cow::into_owned);
    let rows = crate::clip_html::table_cells(&text, gridcraft_core::MAX_ROWS as usize, gridcraft_core::MAX_COLS as usize);
    if rows.iter().all(Vec::is_empty) {
        return None;
    }
    // The cells go through the CSV reader, so numbers, dates and text read exactly as they do there.
    let mut tsv = String::new();
    for row in &rows {
        let fields: Vec<String> = row
            .iter()
            .map(|cell| {
                // The number the page recorded (`x:num`) only when values are read; as text, the
                // cell keeps the text it shows.
                let field = match cell.num.filter(|_| !csv_as_text) {
                    Some(n) => gridcraft_core::number_to_text(n),
                    // Whitespace is already collapsed; non-breaking spaces stay, as in Excel.
                    None => cell.text.clone(),
                };
                if field.contains(['\t', '\n', '\r', '"']) { format!("\"{}\"", field.replace('"', "\"\"")) } else { field }
            })
            .collect();
        tsv.push_str(&fields.join("\t"));
        tsv.push('\n');
    }
    let opts = gridcraft_xlsx::CsvOptions { delimiter: b'\t', parse_values: !csv_as_text, ..Default::default() };
    let read = gridcraft_xlsx::read_csv_with_report(tsv.as_bytes(), &opts).map_err(|e| EngineError::Other(e.to_string()));
    Some(read.map(|(mut wb, report)| {
        wb.csv_delimiter = None;
        // Header cells are bold and centred on top of the style the CSV reader gave them, so a
        // date in a header keeps its date format.
        let headers: Vec<CellRef> = rows
            .iter()
            .enumerate()
            .flat_map(|(r, row)| row.iter().enumerate().filter(|(_, cell)| cell.header && !cell.text.trim().is_empty()).map(move |(c, _)| CellRef::new(r as u32, c as u32)))
            .collect();
        let mut bold: std::collections::HashMap<gridcraft_model::StyleId, gridcraft_model::StyleId> = std::collections::HashMap::new();
        for at in headers {
            let Some(base) = wb.sheet(0).map(|sh| sh.style_id(at)) else { continue };
            let id = *bold.entry(base).or_insert_with(|| {
                wb.styles.derive(base, |st| {
                    st.font.bold = true;
                    st.align.h = gridcraft_model::HAlign::Center;
                })
            });
            if let Some(sh) = wb.sheet_mut(0) {
                sh.set_style(at, id);
            }
        }
        let page_name = find_between(&text, "<x:Name>", "</x:Name>").map(|n| crate::clip_html::normalized(n.trim()));
        match page_name.filter(|n| !n.is_empty()) {
            Some(sheet) => set_first_sheet_name(&mut wb, &sheet),
            None => rename_first_sheet(&mut wb, name),
        }
        let mut warnings = report.warnings;
        if !matches!(kind, Some(FileKind::Html)) {
            warnings.insert(0, format!("'{name}' is a web page (HTML), not a workbook in the format its name says: its table was opened as a sheet. Save as .xlsx to keep your changes."));
        }
        (wb, warnings)
    }))
}

/// The text between the first `open` and the `close` after it, matched case-insensitively.
fn find_between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find(&open.to_ascii_lowercase())?.checked_add(open.len())?;
    let len = lower.get(start..)?.find(&close.to_ascii_lowercase())?;
    text.get(start..start.checked_add(len)?)
}

/// A CSV opens as a sheet named after the file (like Excel).
fn rename_first_sheet(wb: &mut Workbook, path: &str) {
    let stem = std::path::Path::new(path).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Sheet1");
    set_first_sheet_name(wb, stem);
}

/// Names the first sheet `name`, without the characters a sheet name can't hold and cut to 31
/// characters; an empty or reserved result keeps the default name.
fn set_first_sheet_name(wb: &mut Workbook, stem: &str) {
    let clean: String = stem.chars().filter(|c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']')).take(31).collect();
    let clean = clean.trim_matches('\'').to_string();
    // "History" is reserved (see `Workbook::check_sheet_name`): keep the default name instead.
    if !clean.is_empty()
        && !clean.eq_ignore_ascii_case("History")
        && let Some(sh) = wb.sheet_mut(0)
    {
        sh.name = clean;
    }
}

/// Encodes a workbook in the format chosen by `path`'s extension.
pub fn save_bytes(wb: &Workbook, path: &str) -> Result<Vec<u8>> {
    // An unknown or missing extension is refused rather than written as an XLSX under that name:
    // a typo like `.cvs` would otherwise produce a file no other app recognises.
    let Some(kind) = FileKind::from_path(path) else {
        let name = std::path::Path::new(path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or(path);
        return Err(EngineError::Other(format!("{name}: unknown file format. Save as .xlsx, .csv, .tsv, .prn, .json or .html.")));
    };
    save_bytes_as(wb, path, kind)
}

/// Encodes a workbook as `kind`, whatever `path`'s extension says.
pub fn save_bytes_as(wb: &Workbook, path: &str, kind: FileKind) -> Result<Vec<u8>> {
    let sheet = wb.active_sheet();
    match kind {
        // The extension picks the package kind; only the macro-enabled kinds (.xlsm, .xltm) carry
        // the VBA project, so any other name saves without it, as Excel does.
        // Macros, and button actions xlsx has no place for, travel in hidden names.
        FileKind::Xlsx => {
            let named = crate::macros::with_names(wb)?;
            let named = match crate::cmd::controls::with_action_names(named.as_ref().unwrap_or(wb))? {
                Some(w) => Some(w),
                None => named,
            };
            let book = std::path::Path::new(path).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or_default();
            gridcraft_xlsx::write_xlsx_named_with(named.as_ref().unwrap_or(wb), gridcraft_xlsx::XlsxKind::from_path(path), book, XLSX_FUNCTIONS)
                .map_err(|e| EngineError::Other(e.to_string()))
        }
        FileKind::Xls => {
            Err(EngineError::Other("Excel 97-2003 (.xls) is supported for import only. Save as .xlsx or another supported export format.".into()))
        }
        FileKind::Xlsb => Err(EngineError::Other("XLSB is supported for data import only. Save as .xlsx or another supported export format.".into())),
        FileKind::Ods => Err(EngineError::Other("ODS is supported for data import only. Save as .xlsx or another supported export format.".into())),
        FileKind::Sylk => {
            Err(EngineError::Other("SYLK (.slk) is supported for import only. Save as .xlsx or another supported export format.".into()))
        }
        // A workbook read from CSV keeps the separator it was read with (a `;` file stays `;`).
        FileKind::Csv => wb.sheet(sheet).map(|sh| csv(wb, sh, Some(wb.csv_delimiter.unwrap_or(b',')))).transpose().map(Option::unwrap_or_default),
        FileKind::Tsv => wb.sheet(sheet).map(|sh| csv(wb, sh, None)).transpose().map(Option::unwrap_or_default),
        FileKind::Prn => wb.sheet(sheet).map(|sh| prn(wb, sh)).transpose().map(Option::unwrap_or_default),
        FileKind::Json => crate::macros::json_bytes(wb),
        FileKind::Html => to_html(wb, sheet).map(String::into_bytes),
    }
}

/// [`save_bytes`] for the file at `path`: relative paths to linked workbooks are rewritten for
/// its folder, so they still name the same files.
pub fn save_file_bytes(wb: &Workbook, path: &str) -> Result<Vec<u8>> {
    match source_dir(path).and_then(|f| gridcraft_xlsx::rebase_links(wb, &f)) {
        Some(rebased) => save_bytes(&rebased, path),
        None => save_bytes(wb, path),
    }
}

/// The folder of the file at `path`, which relative paths to linked workbooks are relative to.
pub fn source_dir(path: &str) -> Option<std::path::PathBuf> {
    std::path::absolute(path).ok()?.parent().map(std::path::Path::to_path_buf)
}

/// The file at `path` as `CELL("filename")` reports it: absolute, so the folder is the one the
/// user sees. A workbook that arrived as bytes has no path and keeps only its name.
pub fn source_path(path: &str) -> Option<std::path::PathBuf> {
    std::path::absolute(path).ok()
}

/// Save As CSV/Text writes "the text and values as they are displayed in cells" with "all
/// characters in each cell" (Microsoft Support, *Excel formatting and features that are not
/// transferred to other file formats*): number formats applied, never column-width `#####`.
/// Always with en-US separators and names, whatever the workbook's region: CSV is read back with
/// en-US rules (`gridcraft_xlsx::read_csv`), so a regional `1.000` would reopen as 1.
/// One intentional difference: a number shown as General is not narrowed to the cell width and
/// never gets an exponent (`gridcraft_numfmt::format_value_full`). Below 1E+15 it is written as
/// `&` converts it (15 significant digits); from 1E+15 as the shortest digits that read back as
/// the same value (every integer below 1e16 exactly, so long identifiers survive); small numbers
/// that `&` writes in scientific notation as their 15 digits in full.
/// `delimiter` `None` writes a tab-separated file (`.tsv`, `.txt`).
fn csv(wb: &Workbook, sh: &Sheet, delimiter: Option<u8>) -> Result<Vec<u8>> {
    let text = |c| crate::display::value_text(wb, sh, c);
    match delimiter {
        Some(d) => gridcraft_xlsx::write_csv_with_min_columns(sh, d, sh.csv_min_columns, text),
        None => gridcraft_xlsx::write_tsv(sh, text),
    }
    .map_err(|e| EngineError::Other(e.to_string()))
}

/// The active sheet as CSV of raw cell values, for automation: numbers at full precision, dates and
/// times as ISO 8601, booleans `TRUE`/`FALSE`, errors as their text, text as stored. Save As CSV
/// writes displayed text instead ([`save_bytes`]) and stays the default.
pub fn csv_values_bytes(wb: &Workbook) -> Result<Vec<u8>> {
    let Some(sh) = wb.sheet(wb.active_sheet()) else { return Ok(Vec::new()) };
    gridcraft_xlsx::write_csv(sh, wb.csv_delimiter.unwrap_or(b','), |c| match sh.value(c) {
        gridcraft_core::Value::Number(n) if n.is_finite() => {
            let shape = crate::display::parsed(wb.styles.get(sh.style_id(c)).num_fmt.as_str()).date_shape(n);
            match shape.zip(gridcraft_core::date::datetime_from_serial(wb.date_system, n)).and_then(|((date, time), d)| iso(&d, date, time)) {
                Some(s) => s,
                None => n.to_string(),
            }
        }
        gridcraft_core::Value::Text(t) => t.to_string(),
        v => crate::display::value_text_as(wb, &v, "General"),
    })
    .map_err(|e| EngineError::Other(e.to_string()))
}

/// `date` and `time` say which parts the cell's format shows; a format with neither is not a date.
/// Returns `None` when a calendar date is needed but is not a valid Gregorian date (such as
/// Excel's fictitious 1900-02-29 at serial 60 or 1900-01-00 at serial 0), so the caller falls
/// back to the raw serial number.
fn iso(d: &gridcraft_core::date::DateTime, date: bool, time: bool) -> Option<String> {
    if (date || !time) && !gridcraft_core::date::is_valid_gregorian_date(d.year, d.month, d.day) {
        return None;
    }
    let day = format!("{:04}-{:02}-{:02}", d.year, d.month, d.day);
    let mut clock = format!("{:02}:{:02}:{:02}", d.hour, d.minute, d.second);
    if d.milli != 0 {
        clock.push_str(&format!(".{:03}", d.milli));
    }
    Some(match (date, time) {
        (true, true) => format!("{day}T{clock}"),
        (false, true) => clock,
        _ => day,
    })
}

/// Formatted text (`.prn`): the active sheet laid out in columns of characters, one line per row
/// from A1 to the end of the used range:
/// - a visible column is as wide as its width in characters, rounded down, and at least 1; one of
///   the standard width is 10; hidden columns are left out;
/// - text is left-aligned, numbers right-aligned and narrowed as in the grid (`#`s when they
///   don't fit), booleans and errors centred, unless the cell has a horizontal alignment
///   (right-aligned text keeps one space after it);
/// - left-aligned text runs on into empty cells to its right, and past the last column;
/// - spaces at the end of a line are dropped; line ends are CRLF, the encoding is UTF-8.
///
/// Numbers and dates are written as [`csv`] writes them, with en-US separators and names.
fn prn(wb: &Workbook, sh: &Sheet) -> Result<Vec<u8>> {
    use gridcraft_model::HAlign;
    let Some(r) = sh.used_range() else { return Ok(Vec::new()) };
    let limit = gridcraft_xlsx::MAX_CSV_BYTES;
    let standard = (gridcraft_model::points_to_chars(f64::from(sh.default_col_width)).floor() as usize).saturating_add(2);
    let cols: Vec<(u32, usize)> = (0..=r.end.col)
        .filter(|c| !sh.cols.get(c).is_some_and(|i| i.hidden))
        .map(|c| {
            let chars = sh.cols.get(&c).and_then(|i| i.size).map(|px| gridcraft_model::points_to_chars(f64::from(px)).floor() as usize);
            // At least 1, so the size check below also bounds the number of columns.
            (c, chars.unwrap_or(standard).max(1))
        })
        .collect();
    let line_width = cols.iter().fold(0u64, |a, (_, w)| a.saturating_add(*w as u64));
    let least = (u64::from(r.end.row) + 1).saturating_mul(line_width.saturating_add(2));
    if least > limit as u64 {
        return Err(EngineError::Other(format!(
            "the text file would be at least {} MiB, over the limit of {} MiB; export a smaller range",
            least >> 20,
            limit >> 20
        )));
    }
    // Where each column starts on a line (the sum fits: it is below the limit checked above).
    let offsets: Vec<usize> = cols
        .iter()
        .scan(0usize, |at, (_, w)| {
            let start = *at;
            *at = at.saturating_add(*w);
            Some(start)
        })
        .collect();
    let mut out = String::new();
    for row in 0..=r.end.row {
        let mut line: Vec<char> = Vec::new();
        for (i, ((col, width), at)) in cols.iter().zip(offsets.iter().copied()).enumerate() {
            let c = CellRef::new(row, *col);
            let v = sh.value(c);
            if matches!(v, gridcraft_core::Value::Empty) {
                continue;
            }
            let style = wb.styles.get(sh.style_id(c));
            let number = v.is_number();
            let text = match v {
                gridcraft_core::Value::Number(n) if style.num_fmt.as_str().eq_ignore_ascii_case("General") => {
                    gridcraft_numfmt::format_general_fit(n, *width).unwrap_or_else(|| "#".repeat(*width))
                }
                _ => {
                    let t = crate::display::value_text(wb, sh, c);
                    if number && t.chars().count() > *width { "#".repeat(*width) } else { t }
                }
            };
            // A line break inside a cell would end the row's line.
            let text: Vec<char> = text.chars().map(|ch| if matches!(ch, '\r' | '\n') { ' ' } else { ch }).collect();
            let centred = matches!(v, gridcraft_core::Value::Bool(_) | gridcraft_core::Value::Error(_));
            let align = match style.align.h {
                HAlign::Left => HAlign::Left,
                HAlign::Center | HAlign::CenterAcross => HAlign::Center,
                HAlign::Right => HAlign::Right,
                _ if number => HAlign::Right,
                _ if centred => HAlign::Center,
                _ => HAlign::Left,
            };
            // Left-aligned text overflows into the empty cells after it, and past the end.
            let room = if align == HAlign::Left && !number {
                let mut room = *width;
                let mut open = true;
                for (next, w) in cols.iter().skip(i + 1) {
                    if !matches!(sh.value(CellRef::new(row, *next)), gridcraft_core::Value::Empty) {
                        open = false;
                        break;
                    }
                    room = room.saturating_add(*w);
                }
                if open { usize::MAX } else { room }
            } else {
                *width
            };
            let shown: Vec<char> = match align {
                HAlign::Right if !number => text.iter().copied().take(width.saturating_sub(1)).collect(),
                _ => text.iter().copied().take(room).collect(),
            };
            let pad = match align {
                HAlign::Right if number => width.saturating_sub(shown.len()),
                HAlign::Right => width.saturating_sub(shown.len() + 1),
                HAlign::Center => width.saturating_sub(shown.len()) / 2,
                _ => 0,
            };
            // The cell starts at its column; text running on from the left stops there.
            line.resize(at, ' ');
            line.resize(at.saturating_add(pad), ' ');
            line.extend(shown);
        }
        let text: String = line.into_iter().collect();
        out.push_str(text.trim_end_matches(' '));
        out.push_str("\r\n");
        if out.len() > limit {
            return Err(EngineError::Other(format!("the text file would be more than {} MiB (stopped at row {})", limit >> 20, row + 1)));
        }
    }
    Ok(out.into_bytes())
}

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// [`esc`], or `None` once the escaped text would pass `limit` bytes (nothing larger is built).
fn esc_within(s: &str, limit: usize) -> Option<String> {
    let mut out = String::with_capacity(s.len().min(limit));
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
        if out.len() > limit {
            return None;
        }
    }
    Some(out)
}

fn html_cell_css(wb: &Workbook, sh: &Sheet, c: CellRef, dir: CellDir) -> String {
    let st = wb.styles.get(sh.style_id(c));
    let mut css = String::new();
    if st.font.bold {
        css.push_str("font-weight:bold;");
    }
    if st.font.italic {
        css.push_str("font-style:italic;");
    }
    if let Some(h) = st.font.color.hex(&wb.theme) {
        let _ = write!(css, "color:{h};");
    }
    if st.fill.pattern != gridcraft_model::PatternType::None
        && let Some(h) = st.fill.fg.hex(&wb.theme)
    {
        let _ = write!(css, "background:{h};");
    }
    let v = sh.value(c);
    let align = match st.align.h {
        gridcraft_model::HAlign::Center => Some("center"),
        gridcraft_model::HAlign::Right => Some("right"),
        gridcraft_model::HAlign::Left => Some("left"),
        _ if v.is_number() => Some(if sh.right_to_left { "left" } else { "right" }),
        _ if dir == CellDir::Auto => None,
        _ => Some("left"),
    };
    if let Some(align) = align {
        let _ = write!(css, "text-align:{align};");
    }
    css
}

/// How a cell marks its direction in HTML. Text on a right-to-left sheet, or text with
/// right-to-left letters, follows its first strong character (`dir="auto"`), so General
/// alignment puts Arabic and Hebrew on the right. Numbers on a right-to-left sheet stay left to
/// right so `-5` doesn't read `5-`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CellDir {
    Inherit,
    Auto,
    Ltr,
}

impl CellDir {
    fn of(sh: &Sheet, c: CellRef, text: &str) -> CellDir {
        if sh.value(c).is_number() {
            if sh.right_to_left { CellDir::Ltr } else { CellDir::Inherit }
        } else if sh.right_to_left || text.chars().any(is_right_to_left_letter) {
            CellDir::Auto
        } else {
            CellDir::Inherit
        }
    }

    fn attr(self) -> &'static str {
        match self {
            CellDir::Inherit => "",
            CellDir::Auto => " dir=\"auto\"",
            CellDir::Ltr => " dir=\"ltr\"",
        }
    }
}

/// Hebrew, Arabic, Syriac, Thaana, N'Ko and their presentation forms.
fn is_right_to_left_letter(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

fn table_dir(sh: &Sheet) -> &'static str {
    if sh.right_to_left { " dir=\"rtl\"" } else { "" }
}

const CLIPBOARD_HTML_MAX_BYTES: usize = 4 * 1024 * 1024;
const CLIPBOARD_HTML_MAX_CELLS: u64 = 10_000;

/// Most cells the merge index holds: one entry per merged cell inside the exported range.
const MERGE_INDEX_MAX_ENTRIES: usize = 1_000_000;

/// The merge covering each cell of `rect`, as `Sheet::merge_at` would find it (the first in the
/// sheet's list), built once so a table lookup is one probe instead of a scan of every merge.
/// `None` when overlapping merges would cost more than a few visits per cell of `rect`, or merged
/// cells fill more than [`MERGE_INDEX_MAX_ENTRIES`]: a hostile file's merge list can't multiply the
/// work or the memory of a bounded export.
fn merge_index(sh: &Sheet, rect: RangeRef) -> Option<std::collections::HashMap<CellRef, RangeRef>> {
    let mut map = std::collections::HashMap::new();
    let mut left = rect.count().saturating_mul(4);
    for m in &sh.merges {
        let Some(part) = m.intersection(&rect) else { continue };
        left = left.checked_sub(part.count())?;
        for c in part.iter() {
            map.entry(c).or_insert(*m);
        }
        if map.len() > MERGE_INDEX_MAX_ENTRIES {
            return None;
        }
    }
    Some(map)
}

/// An HTML fragment for the same range as `plain_text`, previously produced by
/// `display::range_text`. Large copies keep plain text only; never return a partial table.
pub(crate) fn range_html(wb: &Workbook, sheet: usize, r: RangeRef, plain_text: &str) -> Option<String> {
    let r = crate::display::clipboard_range(r);
    if r.count() > CLIPBOARD_HTML_MAX_CELLS || plain_text.len() > CLIPBOARD_HTML_MAX_BYTES {
        return None;
    }
    let sh = wb.sheet(sheet)?;
    let merges = merge_index(sh, r)?;
    let mut out = ClipboardHtml(String::new());
    write!(out, "<table{} style=\"border-collapse:collapse;font-family:Calibri,Carlito,Arial,sans-serif;font-size:11pt\">", table_dir(sh)).ok()?;
    for row in r.start.row..=r.end.row {
        if sh.is_row_hidden(row) {
            continue;
        }
        out.write_str("<tr>").ok()?;
        for col in r.start.col..=r.end.col {
            let c = CellRef::new(row, col);
            let span = if let Some(merged) = merges.get(&c).and_then(|m| m.intersection(&r)) {
                let first_row = (merged.start.row..=merged.end.row).find(|&row| !sh.is_row_hidden(row))?;
                if c != CellRef::new(first_row, merged.start.col) {
                    continue;
                }
                let rows = (first_row..=merged.end.row).filter(|&row| !sh.is_row_hidden(row)).count();
                format!(" rowspan=\"{rows}\" colspan=\"{}\"", merged.width())
            } else {
                String::new()
            };
            // Use the visible selected cell, even when the merge's original anchor
            // is outside the range or hidden. This matches the plain-text copy.
            let text = crate::display::cell_text(wb, sh, c);
            let dir = CellDir::of(sh, c, &text);
            let css = html_cell_css(wb, sh, c, dir);
            write!(out, "<td style=\"border:1px solid #d4d4d4;padding:2px 4px;white-space:pre-wrap;{css}\"{}{span}>", dir.attr()).ok()?;
            let mut chars = text.chars().peekable();
            while let Some(ch) = chars.next() {
                match ch {
                    '&' => out.write_str("&amp;"),
                    '<' => out.write_str("&lt;"),
                    '>' => out.write_str("&gt;"),
                    '"' => out.write_str("&quot;"),
                    '\r' => {
                        if chars.peek() == Some(&'\n') {
                            chars.next();
                        }
                        out.write_str("<br>")
                    }
                    '\n' => out.write_str("<br>"),
                    _ => out.write_char(ch),
                }
                .ok()?;
            }
            out.write_str("</td>").ok()?;
        }
        out.write_str("</tr>").ok()?;
    }
    out.write_str("</table>").ok()?;
    Some(out.0)
}

/// Enforce the budget while escaping, before HTML expansion can allocate a large string.
struct ClipboardHtml(String);

impl std::fmt::Write for ClipboardHtml {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if s.len() > CLIPBOARD_HTML_MAX_BYTES.saturating_sub(self.0.len()) {
            return Err(std::fmt::Error);
        }
        self.0.push_str(s);
        Ok(())
    }
}

/// Most rows Save as Web Page writes. A sheet whose used range is taller fails instead of losing cells.
const HTML_EXPORT_MAX_ROWS: u32 = 100_001;

/// Rows × columns of one web-page table. Save as Web Page writes every kept row's full used
/// column span into one growing String, so a sparse sheet with a lone far-right cell (or a
/// tall, wide one) would otherwise be gigabytes of `<td></td>` before finishing (#2387).
const HTML_EXPORT_MAX_CELLS: u64 = 4_000_000;

/// Most bytes of one web page. Every cell may hold long text (shared across many cells in the
/// file), so the cell count alone doesn't bound the page; past this the export fails instead.
const HTML_EXPORT_MAX_BYTES: usize = 256 * 1024 * 1024;

fn html_too_big() -> EngineError {
    EngineError::Other(format!("the web page would be over {} MiB. Save as .xlsx or CSV instead.", HTML_EXPORT_MAX_BYTES / (1024 * 1024)))
}

/// A sheet as a standalone HTML table (Save as Web Page). A sheet with pictures gets the sheet's
/// own column widths and row heights so each picture and chart (inline SVG) can sit at its anchor.
pub fn to_html(wb: &Workbook, sheet: usize) -> Result<String> {
    let Some(sh) = wb.sheet(sheet) else { return Ok(String::new()) };
    let fixed = !(sh.images.is_empty() && sh.charts.is_empty());
    let used = sh.used_range();
    let mut out = String::new();
    let _ = write!(
        out,
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>table{{border-collapse:collapse;font-family:Calibri,Carlito,Arial,sans-serif;font-size:11pt{}}}td{{border:1px solid #d4d4d4;padding:{};white-space:nowrap{}}}</style></head><body>",
        esc(&sh.name),
        if fixed { ";table-layout:fixed" } else { "" },
        if fixed { "0 4px" } else { "2px 4px" },
        if fixed { ";overflow:hidden;line-height:1" } else { "" }
    );
    if fixed {
        out.push_str("<div style=\"position:relative\">");
    }
    let _ = write!(out, "<table{}", table_dir(sh));
    if let (true, Some(r)) = (fixed, used) {
        let width: f32 = (r.start.col..=r.end.col).map(|c| sh.col_width(c)).sum();
        let _ = write!(out, " style=\"width:{width}px\"");
    }
    out.push('>');
    if let Some(r) = used {
        if r.height() > HTML_EXPORT_MAX_ROWS {
            return Err(EngineError::Other(format!(
                "the sheet is too tall for a web page ({} rows, at most {HTML_EXPORT_MAX_ROWS}). Save as .xlsx or CSV instead.",
                r.height()
            )));
        }
        // The table is one growing String: every kept row writes a `<td>` for the whole used
        // column span (unless the sheet has no row that is that wide). A tall, wide sheet
        // (or a sparse one with a lone far-right cell) would be gigabytes before finishing,
        // so the rectangle itself is bounded (#2387).
        if u64::from(r.height()) * u64::from(r.width()) > HTML_EXPORT_MAX_CELLS {
            return Err(EngineError::Other(format!(
                "the sheet is too tall × wide for a web page ({} × {} cells, at most {HTML_EXPORT_MAX_CELLS}). Save as .xlsx or CSV instead.",
                r.height(),
                r.width()
            )));
        }
        let merges = merge_index(sh, r)
            .ok_or_else(|| EngineError::Other("the sheet's merged cells overlap too much, or cover too many cells, for a web page.".into()))?;
        // Visible rows and columns of the table before each line, so a merge's span is counted
        // in constant time whatever the file says its size is.
        let visible_before = |hidden: &dyn Fn(u32) -> bool, from: u32, to: u32| {
            let mut v = Vec::with_capacity((to - from) as usize + 2);
            v.push(0u32);
            for line in from..=to {
                v.push(v.last().copied().unwrap_or(0) + u32::from(!hidden(line)));
            }
            v
        };
        let rows_before = visible_before(&|y| sh.is_row_hidden(y), r.start.row, r.end.row);
        let cols_before = visible_before(&|x| sh.is_col_hidden(x), r.start.col, r.end.col);
        let visible = |before: &[u32], from: u32, a: u32, b: u32| {
            let at = |line: u32| before.get((line - from) as usize).copied().unwrap_or(0);
            at(b + 1) - at(a)
        };
        if fixed {
            out.push_str("<colgroup>");
            for col in (r.start.col..=r.end.col).filter(|&c| !sh.is_col_hidden(c)) {
                let _ = write!(out, "<col style=\"width:{}px\">", sh.col_width(col));
            }
            out.push_str("</colgroup>");
        } else if cols_before.last().copied() != Some(r.width()) {
            // Keep every logical column so hidden cells retain their values and merges keep their spans.
            out.push_str("<colgroup>");
            for col in r.start.col..=r.end.col {
                out.push_str(if sh.is_col_hidden(col) { "<col style=\"visibility:collapse;width:0\">" } else { "<col>" });
            }
            out.push_str("</colgroup>");
        }
        for row in r.start.row..=r.end.row {
            if sh.is_row_hidden(row) {
                continue;
            }
            if fixed {
                let _ = write!(out, "<tr style=\"height:{}px\">", sh.row_height(row));
            } else {
                out.push_str("<tr>");
            }
            for col in r.start.col..=r.end.col {
                let c = CellRef::new(row, col);
                let merge = merges.get(&c);
                if merge.is_some_and(|m| m.start != c) || (fixed && sh.is_col_hidden(col)) {
                    continue;
                }
                let text = crate::display::cell_text(wb, sh, c);
                let dir = CellDir::of(sh, c, &text);
                let css = html_cell_css(wb, sh, c, dir);
                let span = merge
                    .map(|m| {
                        // Spans count the table's visible lines: the merge is clipped to the table,
                        // and a hidden row takes no line. The ordinary table keeps hidden columns,
                        // so its colspan is the merge's width.
                        let rows = visible(&rows_before, r.start.row, m.start.row, m.end.row.min(r.end.row));
                        let cols = if fixed { visible(&cols_before, r.start.col, m.start.col, m.end.col.min(r.end.col)) } else { m.width() };
                        format!(" rowspan=\"{rows}\" colspan=\"{cols}\"")
                    })
                    .unwrap_or_default();
                // The text is escaped only as far as the page still has room for it.
                let Some(escaped) = esc_within(&text, HTML_EXPORT_MAX_BYTES.saturating_sub(out.len())) else { return Err(html_too_big()) };
                let _ = write!(out, "<td style=\"{css}\"{}{span}>{escaped}</td>", dir.attr());
                if out.len() > HTML_EXPORT_MAX_BYTES {
                    return Err(html_too_big());
                }
            }
            out.push_str("</tr>");
        }
    }
    out.push_str("</table>");
    if fixed {
        // Sheet units are CSS pixels; the table starts at the used range, not at A1.
        // Indexed positions: each anchor would otherwise sum every custom row and column before it.
        let ri = LineIndex::new(&sh.rows, sh.default_row_height, gridcraft_core::MAX_ROWS);
        let ci = LineIndex::new(&sh.cols, sh.default_col_width, gridcraft_core::MAX_COLS);
        let (left, top) = used.map_or((0.0, 0.0), |r| (ci.start(r.start.col), ri.start(r.start.row)));
        let place = |a: &gridcraft_model::Anchor| {
            format!(
                "position:absolute;left:{}px;top:{}px;width:{}px;height:{}px",
                ci.start(a.cell.col) - left + f64::from(a.dx),
                ri.start(a.cell.row) - top + f64::from(a.dy),
                a.width.max(0.0),
                a.height.max(0.0)
            )
        };
        for im in &sh.images {
            // The base64 text is a third longer than the picture: refused before it is built.
            if out.len().saturating_add(im.data.len().div_ceil(3).saturating_mul(4)) > HTML_EXPORT_MAX_BYTES {
                return Err(html_too_big());
            }
            // The attributes are escaped only as far as the page has room for them.
            let room = HTML_EXPORT_MAX_BYTES.saturating_sub(out.len());
            let (Some(mime), Some(alt)) = (esc_within(&im.mime, room), esc_within(&im.alt, room)) else { return Err(html_too_big()) };
            let _ = write!(out, "<img src=\"data:{mime};base64,{}\" alt=\"{alt}\" style=\"{}\">", base64_encode(&im.data), place(&im.anchor));
            if out.len() > HTML_EXPORT_MAX_BYTES {
                return Err(html_too_big());
            }
        }
        let mut svg_budget = crate::chart_svg::MAX_PAGE_SVG_BYTES;
        for ch in &sh.charts {
            if let Some(svg) = crate::chart_svg::chart_svg(wb, sheet, ch, &place(&ch.anchor), svg_budget)? {
                svg_budget -= svg.len();
                out.push_str(&svg);
                if out.len() > HTML_EXPORT_MAX_BYTES {
                    return Err(html_too_big());
                }
            }
        }
        out.push_str("</div>");
    }
    out.push_str("</body></html>");
    if out.len() > HTML_EXPORT_MAX_BYTES {
        return Err(html_too_big());
    }
    Ok(out)
}

thread_local! {
    /// How many [`ScriptSandbox`]es are alive on this thread.
    static SCRIPT_SANDBOX: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While one is alive, [`read_file`] and [`write_file`] on this thread refuse every path: a
/// stored script's steps run inside one (#2178), so no command reaches the file system from a
/// script whatever its parameters are called. Dropping it (also on unwind) lifts the refusal.
pub struct ScriptSandbox(std::marker::PhantomData<*const ()>);

impl ScriptSandbox {
    pub fn enter() -> Self {
        let _ = SCRIPT_SANDBOX.try_with(|c| c.set(c.get().saturating_add(1)));
        ScriptSandbox(std::marker::PhantomData)
    }
}

impl Drop for ScriptSandbox {
    fn drop(&mut self) {
        let _ = SCRIPT_SANDBOX.try_with(|c| c.set(c.get().saturating_sub(1)));
    }
}

/// Refuses file access while a [`ScriptSandbox`] is alive (and, failing closed, while the
/// thread is being torn down).
fn script_sandbox_check(path: &str) -> Result<()> {
    if SCRIPT_SANDBOX.try_with(|c| c.get() > 0).unwrap_or(true) {
        return Err(EngineError::Other(format!("{path}: scripts, and macro steps without the permission, can't read or write files")));
    }
    Ok(())
}

/// The largest native file the reader still touches: its own cap plus one, used to stop
/// reads whose bytes arrive faster than metadata can claim (device files, growing files).
const MAX_READ_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub fn read_file(path: &str) -> Result<Vec<u8>> {
    let buf = read_file_head(path, MAX_READ_BYTES + 1)?;
    if buf.len() as u64 > MAX_READ_BYTES {
        return Err(EngineError::Other("files larger than 2 GB aren't supported".into()));
    }
    Ok(buf)
}

/// At most the first `max` bytes of the file at `path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_file_head(path: &str, max: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    script_sandbox_check(path)?;
    let f = crate::file_access::open_read(path).map_err(EngineError::Other)?;
    // A symlink to an endless device reports length 0 but streams forever, so metadata
    // alone never bounds the read: require a real file and cap the bytes actually taken.
    if !f.metadata().map_err(|e| EngineError::Other(format!("{path}: {e}")))?.is_file() {
        return Err(EngineError::Other(format!("{path}: only regular files can be opened")));
    }
    let mut buf = Vec::new();
    let mut limited = (&f).take(max);
    limited.read_to_end(&mut buf).map_err(|e| EngineError::Other(format!("{path}: {e}")))?;
    Ok(buf)
}

#[cfg(target_arch = "wasm32")]
pub fn read_file_head(path: &str, _max: u64) -> Result<Vec<u8>> {
    script_sandbox_check(path)?;
    Err(EngineError::Other(format!("{path}: no file system in the browser")))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_file(path: &str, bytes: &[u8]) -> Result<()> {
    script_sandbox_check(path)?;
    let roots = crate::file_access::current();
    let (dir, name) = crate::file_access::write_parent(path, roots.as_deref()).map_err(EngineError::Other)?;
    let metadata = dir.metadata(&name).or_else(|err| {
        // A desktop save may replace a symlink to a file outside its immediate parent.
        // Only follow that link with ambient authority when no automation roots are active.
        if roots.is_none() && dir.symlink_metadata(&name).is_ok_and(|m| m.file_type().is_symlink()) {
            std::fs::metadata(path).map(cap_std::fs::Metadata::from_just_metadata)
        } else {
            Err(err)
        }
    });
    atomic_write(&dir, &name, bytes, metadata).map_err(|e| EngineError::Other(format!("{path}: {e}")))
}

/// Each save owns an exclusively created, unpredictable temporary name. A stale temporary
/// file never blocks a later save; creation, cleanup and rename stay on the pinned directory.
#[cfg(not(target_arch = "wasm32"))]
fn atomic_write(
    dir: &cap_std::fs::Dir,
    name: &std::ffi::OsStr,
    bytes: &[u8],
    metadata: std::io::Result<cap_std::fs::Metadata>,
) -> std::io::Result<()> {
    use std::io::Write;
    let prior_meta = match metadata {
        Ok(meta) => Some(meta),
        // Only an absent leaf is new. A dangling or unresolvable symlink is not permission
        // to replace an existing destination with the ordinary creation mode. A regular file that
        // appeared since the first look (another save published first) is an existing destination.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match dir.symlink_metadata(name) {
            Err(leaf) if leaf.kind() == std::io::ErrorKind::NotFound => None,
            Ok(leaf) if leaf.is_file() => Some(leaf),
            _ => return Err(e),
        },
        Err(e) => return Err(e),
    };
    #[cfg(not(unix))]
    let prior = prior_meta.as_ref().map(|m| m.permissions());
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    // Over an existing file the replacement starts owner-only, whatever the umask: its group is
    // still the saving user's primary one until it is changed below, and a member of that group
    // must not be able to open it (and keep the descriptor) before then.
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        opts.mode(if prior_meta.is_some() { 0o600 } else { 0o644 });
    }
    let mut created = None;
    for _ in 0..32 {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(std::io::Error::other)?;
        let suffix = u128::from_le_bytes(random);
        let tmp = format!(".gridcraft-{suffix:032x}.sctmp");
        match dir.open_with(&tmp, &opts) {
            Ok(file) => {
                created = Some((tmp, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let (tmp, file) = created.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::AlreadyExists, "cannot create a unique save file"))?;
    #[cfg(unix)]
    let mut file = file.into_std();
    // Restore the old group before its mode; a failed group restore must not grant access to
    // the saving user's different group. The temporary file starts owner-only until this point.
    #[cfg(unix)]
    if let Some(m) = &prior_meta {
        use cap_std::fs::MetadataExt as _;
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let _ = std::os::unix::fs::fchown(&file, None, Some(m.gid()));
        let group_kept = file.metadata().map(|now| now.gid() == m.gid()).inspect_err(|_| {
            let _ = dir.remove_file(&tmp);
        })?;
        if let Some(mode) = restored_mode(m.mode(), group_kept) {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(mode));
        }
    }

    #[cfg(not(unix))]
    let mut file = file;
    #[cfg(not(unix))]
    if let Some(p) = prior {
        let _ = file.set_permissions(p);
    }
    // Flush before rename, preserving the unsupported-filesystem fallback.
    let result = file
        .write_all(bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all().or_else(|e| if full_sync_unsupported(&e) { Ok(()) } else { Err(e) }));
    // Close before rename, including on Windows; no other attempt ever owns this name.
    drop(file);
    let result = result.and_then(|()| dir.rename(&tmp, dir, name));
    if result.is_err() {
        let _ = dir.remove_file(&tmp);
    }
    // The held directory remains the authority for the best-effort directory flush.
    #[cfg(unix)]
    if result.is_ok()
        && let Ok(directory) = dir.open(".")
    {
        let _ = directory.sync_all();
    }
    result
}

/// True when a flush failed only because the file system cannot do it: on Unix ENOTTY (25, what
/// `fcntl(F_FULLFSYNC)` returns on such volumes; on Windows 25 is ERROR_SEEK, a real failure), on
/// Apple targets ENOTSUP (45, which std leaves uncategorized there), or an unsupported-operation
/// error (EOPNOTSUPP/ENOSYS, and ENOTSUP where it equals EOPNOTSUPP). Any other error is a real
/// failure.
#[cfg(not(target_arch = "wasm32"))]
fn full_sync_unsupported(e: &std::io::Error) -> bool {
    flush_unsupported_on(e, cfg!(unix), cfg!(target_vendor = "apple"))
}

/// [`full_sync_unsupported`] for a given platform, so each platform's raw codes can be tested
/// on any host.
#[cfg(not(target_arch = "wasm32"))]
fn flush_unsupported_on(e: &std::io::Error, unix: bool, apple: bool) -> bool {
    let raw = e.raw_os_error();
    (unix && raw == Some(25)) || (apple && raw == Some(45)) || e.kind() == std::io::ErrorKind::Unsupported
}

/// Restore the saved mode only when the old group is kept. Otherwise leave the temporary
/// file's restrictive permissions unchanged: old group members could now match the other class.
#[cfg(unix)]
fn restored_mode(old: u32, group_kept: bool) -> Option<u32> {
    group_kept.then_some(old & 0o7777)
}

#[cfg(target_arch = "wasm32")]
pub fn write_file(path: &str, _bytes: &[u8]) -> Result<()> {
    script_sandbox_check(path)?;
    Err(EngineError::Other(format!("{path}: no file system in the browser")))
}

pub fn base64_encode(data: &[u8]) -> String {
    gridcraft_model::b64::encode(data)
}

/// Base64, or a `data:` URL's base64 payload.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.split_once(',').filter(|(h, _)| h.starts_with("data:")).map(|(_, b)| b).unwrap_or(s);
    gridcraft_model::b64::decode(s)
}

/// Pixel size of a PNG or JPEG from its header.
pub fn image_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        let w = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
        return Some((w, h));
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < data.len() {
            if *data.get(i)? != 0xFF {
                i += 1;
                continue;
            }
            let marker = *data.get(i + 1)?;
            let len = u16::from_be_bytes([*data.get(i + 2)?, *data.get(i + 3)?]) as usize;
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let h = u16::from_be_bytes([*data.get(i + 5)?, *data.get(i + 6)?]) as u32;
                let w = u16::from_be_bytes([*data.get(i + 7)?, *data.get(i + 8)?]) as u32;
                return Some((w, h));
            }
            i += 2 + len;
        }
    }
    None
}

#[cfg(test)]
mod tests;

/// The separator delimited text uses: comma, semicolon or tab, picked as the CSV reader picks it
/// when none is given (consistent field counts over its first records; comma when none fits).
pub fn guess_separator(text: &str) -> char {
    char::from(craft_csv::sniff_delimiter(text, '"'))
}
