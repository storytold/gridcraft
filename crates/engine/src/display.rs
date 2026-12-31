//! How cells look as text: number formats applied, for the grid, clipboard, CSV and agents.

use gridcraft_core::{CellRef, RangeRef, Region, Value};
use gridcraft_model::{Sheet, Workbook};
use gridcraft_numfmt::{Formatted, NumberFormat, format_value_full, format_value_in};

/// Parsed number formats are cached by code, per thread (numfmt's cache).
pub(crate) fn parsed(code: &str) -> NumberFormat {
    // A code of more bytes than 4 × the character limit can't be within it: it shows as General
    // without being hashed or scanned again for every cell that shares it.
    if code.len() > 4 * gridcraft_numfmt::MAX_FORMAT_CODE_CHARS {
        return NumberFormat::parse("General");
    }
    NumberFormat::parse_cached(code)
}

/// The parsed format of `code`; one longer than the character limit is a General format that keeps
/// the code it was made from. The engine itself formats through `parsed`, which doesn't copy it.
pub fn number_format(code: &str) -> NumberFormat {
    if code.len() > 4 * gridcraft_numfmt::MAX_FORMAT_CODE_CHARS {
        return NumberFormat::parse(code);
    }
    parsed(code)
}

/// Formats a value with a format code.
pub fn format(v: &Value, code: &str, wb: &Workbook) -> Formatted {
    format_in(v, code, wb, wb.region)
}

/// [`format`] in an explicit region instead of the workbook's.
pub fn format_in(v: &Value, code: &str, wb: &Workbook, region: &Region) -> Formatted {
    format_value_in(v, &parsed(code), wb.date_system, region)
}

/// Whether typing `t` back into a General cell would not give the text `t` again (it would parse
/// as a number, boolean, error, date or formula, or lose a leading apostrophe). Such text is shown
/// for editing with a leading `'`, as Excel does for text carrying a quote prefix, so that
/// committing the editor unchanged keeps the cell as text.
fn text_needs_quote_prefix(t: &str, sys: gridcraft_core::date::DateSystem) -> bool {
    if t.is_empty() {
        return false;
    }
    let first = t.chars().next();
    if matches!(first, Some('=' | '\'')) {
        return true;
    }
    // A `+` or `-` entry that reads as a formula becomes one (`+5+4`, `-abc`); one that doesn't
    // stays text (`--`, `+49 170 1234567`), as `input_to_cell` decides it.
    if matches!(first, Some('+' | '-'))
        && gridcraft_core::parse::starts_formula(t)
        && crate::cmd::edit::parse_typed_formula(t).is_ok_and(|e| crate::cmd::edit::check_arg_counts(&e).is_ok())
    {
        return true;
    }
    !matches!(gridcraft_core::parse::parse_input(t, sys).value, Value::Text(ref x) if x.as_ref() == t)
}

/// What the cell editor and the formula bar start from. Same as `Cell::input_text`, except that a
/// constant number in a date or time format is shown as a date (as the grid shows it), not as its
/// serial. When the formatted text would not read back as the same date (for example
/// `dddd, mmmm d`), an ISO `yyyy-mm-dd` (with `hh:mm:ss` for a time of day; just `hh:mm:ss`
/// for a time alone) is used instead, and if even that would not read back, the serial.
pub fn edit_text(wb: &Workbook, sheet: &Sheet, c: CellRef) -> String {
    let raw = sheet.input_text(c);
    let Some(cell) = sheet.cell(c) else { return raw };
    if let Value::Text(t) = &cell.value
        && cell.formula.is_none()
        && wb.styles.get(cell.style).num_fmt.as_str() != "@"
        && (text_needs_quote_prefix(t, wb.date_system)
            || gridcraft_core::parse::canonical_typed_input(t, wb.date_system, wb.region).is_some_and(|c| !c.starts_with('\'')))
    {
        return format!("'{raw}");
    }
    let Value::Number(n) = &cell.value else { return raw };
    let code = wb.styles.get(cell.style).num_fmt.as_str();
    // Formulas, Python code and Text-formatted cells keep their canonical text.
    if cell.formula.is_some() || cell.py.is_some() || code == "@" {
        return raw;
    }
    let number = || if wb.region.decimal == '.' { raw.clone() } else { raw.replace('.', &wb.region.decimal.to_string()) };
    if !parsed(code).is_date() {
        return number();
    }
    // Read the candidate back as the editor commits it, in the region's conventions first, so a
    // date shown as `1.000` isn't taken back as a grouped 1000.
    let reads_back = |s: &str| {
        let entry = match gridcraft_core::parse::canonical_typed_input(s, wb.date_system, wb.region) {
            Some(c) if c.starts_with('\'') => return false,
            Some(c) => c,
            None => s.to_string(),
        };
        matches!(gridcraft_core::parse::parse_input(&entry, wb.date_system).value, Value::Number(m) if (m - n).abs() < 1e-9)
    };
    let shown = format(&cell.value, code, wb).text;
    if reads_back(&shown) {
        return shown;
    }
    let Some(dt) = gridcraft_core::date::datetime_from_serial(wb.date_system, *n) else { return number() };
    let time = format!("{:02}:{:02}:{:02}", dt.hour, dt.minute, dt.second);
    let date = format!("{:04}-{:02}-{:02}", dt.year, dt.month, dt.day);
    let iso = if *n < 1.0 {
        time
    } else if n.fract() == 0.0 {
        date
    } else {
        format!("{date} {time}")
    };
    if reads_back(&iso) { iso } else { number() }
}

/// Whether `c` has a formula or Python code that must not be shown: its cell is formatted
/// Hidden on a protected sheet. A spilled cell follows its anchor.
pub fn formula_hidden(wb: &Workbook, sheet: &Sheet, c: CellRef) -> bool {
    if !sheet.is_protected() {
        return false;
    }
    let at = match sheet.cell(c) {
        Some(x) if x.formula.is_some() || x.py.is_some() => c,
        _ => match sheet.spill_ranges.iter().find(|(_, r)| r.contains(c)) {
            Some((anchor, _)) => *anchor,
            None => return false,
        },
    };
    wb.styles.get(sheet.style_id(at)).protection.hidden
}

/// Only text values and visible formula text can wrap across lines. A number format does not
/// turn a numeric value into text for layout.
pub fn cell_can_wrap(wb: &Workbook, sheet: &Sheet, c: CellRef, value: &Value) -> bool {
    matches!(value, Value::Text(_))
        || (sheet.show_formulas && sheet.cell(c).is_some_and(|cell| cell.formula.is_some()) && !formula_hidden(wb, sheet, c))
}

/// The text a cell shows (General up to the 11-character cell width; the grid narrows General
/// further to fit the column).
pub fn cell_text(wb: &Workbook, sheet: &Sheet, c: CellRef) -> String {
    cell_text_in(wb, sheet, c, wb.region)
}

/// [`cell_text`] in an explicit region.
pub fn cell_text_in(wb: &Workbook, sheet: &Sheet, c: CellRef, region: &Region) -> String {
    if sheet.show_formulas
        && let Some(f) = sheet.cell(c).and_then(|x| x.formula.as_ref())
        && !formula_hidden(wb, sheet, c)
    {
        return format!("={}", f.text);
    }
    shown_text_in(wb, sheet, c, region)
}

/// A cell's value with its number format applied, independent of column width: no `#####`
/// and no General narrowing (Save As CSV/Text writes this). Formulas give their result. A number
/// shown as General (also through a coloured or sectioned General, or a Text format) is written
/// as [`format_value_full`] writes it, never with an exponent: `&`'s 15 significant digits below
/// 1E+15 (`124412140710`, not `1.24412E+11`), the shortest round-trip digits from 1E+15 (every
/// integer below 1e16 exactly). Excel writes the cell display. Always en-US, whatever the
/// workbook's region: CSV is read back with en-US rules, so a region's separators must not reach it.
pub fn value_text(wb: &Workbook, sheet: &Sheet, c: CellRef) -> String {
    value_text_of(wb, sheet, c, &sheet.value(c))
}

/// [`value_text`] of a value given apart from the cell (a formula's result not yet stored),
/// through the cell's number format.
pub(crate) fn value_text_of(wb: &Workbook, sheet: &Sheet, c: CellRef, v: &Value) -> String {
    let style = wb.styles.get(sheet.style_id(c));
    with_fill_space(format_value_full(v, &parsed(style.num_fmt.as_str()), wb.date_system))
}

/// A cell's value through its number format in `region`, General at the 11-character cell width.
fn shown_text_in(wb: &Workbook, sheet: &Sheet, c: CellRef, region: &Region) -> String {
    let style = wb.styles.get(sheet.style_id(c));
    value_text_as_in(wb, &sheet.value(c), style.num_fmt.as_str(), region)
}

/// A value through a format code given apart from a cell, as a cell shows it (General at the
/// 11-character cell width). Print takes the code from the cell's effective look, which a
/// conditional format can override.
pub fn value_text_as(wb: &Workbook, v: &Value, code: &str) -> String {
    value_text_as_in(wb, v, code, wb.region)
}

/// [`value_text_as`] in an explicit region.
pub fn value_text_as_in(wb: &Workbook, v: &Value, code: &str, region: &Region) -> String {
    with_fill_space(format_in(v, code, wb, region))
}

/// A value through a format code given apart from a cell, not narrowed to the cell width: a number
/// shown as General keeps every digit (`124412140710`, not `1.24412E+11`), as [`format_value_full`]
/// writes it. For comparing values, where the display text's rounding would merge two of them.
pub(crate) fn value_text_full_as(wb: &Workbook, v: &Value, code: &str) -> String {
    with_fill_space(format_value_full(v, &parsed(code), wb.date_system))
}

/// The formatted text with a single space where a `*x` repeat fill would expand.
fn with_fill_space(f: Formatted) -> String {
    match f.fill {
        Some((_, pos)) => {
            let mut t = f.text;
            if pos <= t.len() && t.is_char_boundary(pos) {
                t.insert(pos, ' ');
            }
            t
        }
        None => f.text,
    }
}

/// Tab-separated text of a range, as the system clipboard gets it. Always en-US, whatever the
/// workbook's region: `edit.paste` and Get Data from a range read it back the en-US way, so a
/// regional `1.234,50` would come back as text.
pub fn range_text(wb: &Workbook, sheet: usize, r: RangeRef) -> String {
    let Some(sh) = wb.sheet(sheet) else { return String::new() };
    let mut out = String::new();
    let r = clipboard_range(r);
    for row in r.start.row..=r.end.row {
        if sh.is_row_hidden(row) {
            continue;
        }
        let mut first = true;
        for col in r.start.col..=r.end.col {
            if !first {
                out.push('\t');
            }
            first = false;
            let t = cell_text_in(wb, sh, CellRef::new(row, col), &gridcraft_core::region::EN_US);
            // Like Excel, only text with a tab or line break is quoted (its quotes doubled);
            // `say "hi"` is copied as it is (#2225).
            if t.contains(['\t', '\n', '\r']) {
                out.push('"');
                out.push_str(&t.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(&t);
            }
        }
        out.push('\n');
    }
    out
}

/// The existing plain-text clipboard limit, shared with its HTML representation.
pub(crate) fn clipboard_range(r: RangeRef) -> RangeRef {
    if r.count() > 2_000_000 { RangeRef::new(r.start, r.start.offset_clamped(1999, 999)) } else { r }
}

/// Status-bar statistics for a selection: average, count (non-empty), numerical count, min,
/// max, sum.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Stats {
    pub count: u64,
    pub numeric: u64,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
    pub average: Option<f64>,
}

/// Whether a cell can be visited twice: two selected ranges overlap, or a spill value sits in a
/// selected range. A plain single range with no spills needs no per-cell set at all.
fn may_visit_twice(sheet: &Sheet, ranges: &[RangeRef], used: Option<RangeRef>) -> bool {
    // Pairwise checks are quadratic; a selection of this many ranges just tracks.
    if ranges.len() > 64 {
        return true;
    }
    let overlap = ranges.iter().enumerate().any(|(i, a)| ranges.iter().skip(i + 1).any(|b| a.intersection(b).is_some()));
    if overlap || sheet.spill.is_empty() {
        return overlap;
    }
    // Clip to the used range first, as `stats` does: the spill scan walks every row-major key between the corners.
    let Some(used) = used else { return false };
    ranges.iter().filter_map(|r| r.intersection(&used)).any(|r| sheet.spill.range(r.start..=r.end).any(|(c, _)| r.contains(*c)))
}

pub fn stats(sheet: &Sheet, ranges: &[RangeRef]) -> Stats {
    let mut s = Stats { min: f64::INFINITY, max: f64::NEG_INFINITY, ..Default::default() };
    // Only a sheet with spills needs its used range here: the cell store is sparse, so walking a
    // selected range already visits just the stored cells inside it, and clipping to the bounding
    // box of every stored cell on the sheet would scan the whole sheet for every selection.
    let used = (!sheet.spill.is_empty()).then(|| sheet.used_range()).flatten();
    // Cells are only visited twice when ranges overlap or a spill sits on a cell, so one plain
    // range (the usual drag selection) skips the per-cell set entirely.
    let track = may_visit_twice(sheet, ranges, used);
    let mut seen = std::collections::HashSet::new();
    for r in ranges {
        let mut visit = |c: CellRef, v: &Value| {
            if v.is_empty() || sheet.is_row_hidden(c.row) || (track && !seen.insert(c)) {
                return;
            }
            s.count += 1;
            if let Value::Number(n) = v {
                s.numeric += 1;
                s.sum += n;
                s.min = s.min.min(*n);
                s.max = s.max.max(*n);
            }
        };
        for (c, cell) in sheet.cells.iter_range(*r) {
            visit(c, &cell.value);
        }
        if let Some(sr) = used.and_then(|u| r.intersection(&u)) {
            for (c, v) in sheet.spill.range(sr.start..=sr.end) {
                if sr.contains(*c) {
                    visit(*c, v);
                }
            }
        }
    }
    if s.numeric > 0 {
        s.average = Some(s.sum / s.numeric as f64);
    } else {
        s.min = 0.0;
        s.max = 0.0;
    }
    s
}

#[cfg(test)]
mod stats_tests {
    use super::*;
    use gridcraft_model::{Cell, LineInfo, StyleId};

    #[test]
    fn stats_count_each_cell_once_for_one_range_and_for_overlapping_ranges() {
        let mut sh = Sheet::new("S");
        for (i, n) in [4.0, -1.0, 9.0, 2.0].into_iter().enumerate() {
            sh.set_value(CellRef::new(i as u32, 0), Value::Number(n));
        }
        let one = stats(&sh, &[RangeRef::parse("A1:A4").unwrap()]);
        assert_eq!((one.count, one.numeric, one.sum, one.min, one.max), (4, 4, 14.0, -1.0, 9.0));
        // A2:A3 lies inside A1:A4 and must not be counted again.
        let two = stats(&sh, &[RangeRef::parse("A1:A4").unwrap(), RangeRef::parse("A2:A3").unwrap()]);
        assert_eq!((two.count, two.numeric, two.sum, two.min, two.max), (4, 4, 14.0, -1.0, 9.0));
    }

    #[test]
    fn styled_empty_cells_are_ignored_and_hidden_rows_are_skipped() {
        let mut sh = Sheet::new("S");
        let style = StyleId(1);
        sh.set_cell(CellRef::new(0, 3), Cell::styled(Value::Empty, style));
        sh.set_cell(CellRef::new(1, 3), Cell::styled(Value::Empty, style));
        sh.set_value(CellRef::new(2, 3), Value::Number(5.0));
        sh.rows.insert(2, LineInfo { hidden: true, ..Default::default() });
        let r = |a1: &str| RangeRef::parse(a1).unwrap();
        let all = stats(&sh, &[r("A1:M1048576")]);
        assert_eq!((all.count, all.numeric), (0, 0), "style-only cells do not count; the only value is on a hidden row");
        sh.rows.clear();
        let visible = stats(&sh, &[r("D1:D1048576")]);
        assert_eq!((visible.count, visible.numeric, visible.sum), (1, 1, 5.0));
        // Empty styled cells in a sheet with a spill elsewhere do not need duplicate tracking.
        sh.spill.insert(CellRef::new(0, 20), Value::Number(7.0));
        sh.spill_ranges.insert(CellRef::new(0, 20), RangeRef::cell(CellRef::new(0, 20)));
        let again = stats(&sh, &[r("D1:D1048576")]);
        assert_eq!((again.count, again.numeric, again.sum), (1, 1, 5.0));
    }

    #[test]
    fn duplicates_are_only_tracked_for_overlapping_ranges_or_spills_in_range() {
        let mut sh = Sheet::new("S");
        sh.spill.insert(CellRef::new(0, 5), Value::Number(1.0));
        sh.spill_ranges.insert(CellRef::new(0, 5), RangeRef::parse("F1:F2").unwrap());
        let r = |a: &str| RangeRef::parse(a).unwrap();
        let used = sh.used_range();
        assert!(!may_visit_twice(&sh, &[r("A1:A4"), r("C1:C4")], used), "disjoint ranges, spill elsewhere");
        assert!(may_visit_twice(&sh, &[r("A1:A4"), r("A4:B4")], used));
        assert!(may_visit_twice(&sh, &[r("F1:F2"), r("A1:A4")], used), "a spill cell inside a range");
        // A spill value outside the used range is never visited, so it needs no tracking.
        let mut outside = Sheet::new("S");
        outside.set_value(CellRef::new(0, 0), Value::Number(1.0));
        outside.spill.insert(CellRef::new(0, 5), Value::Number(1.0));
        assert!(!may_visit_twice(&outside, &[r("A1:G2")], outside.used_range()));
        // Spills inside a range are counted once, alongside overlapping ordinary ranges.
        sh.set_value(CellRef::new(0, 0), Value::Number(2.0));
        sh.set_value(CellRef::new(0, 1), Value::Number(3.0));
        let mixed = stats(&sh, &[r("A1:F1"), r("B1:C1")]);
        assert_eq!((mixed.count, mixed.numeric, mixed.sum), (3, 3, 6.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format code far past Excel's 255 characters shows its values as General, for every cell
    /// that shares it, without being hashed into the cache each time.
    #[test]
    fn an_overlong_code_formats_as_general() {
        let wb = Workbook::new();
        let code = format!("0.00{}", "\"x\"".repeat(400_000));
        for _ in 0..1_000 {
            assert_eq!(format(&Value::Number(1.5), &code, &wb).text, "1.5");
        }
        assert_eq!(format(&Value::Number(1.5), "0.00", &wb).text, "1.50");
    }

    /// The public `number_format` keeps the code of an overlong format; it is General, but not the
    /// same format as a real `General`.
    #[test]
    fn number_format_keeps_an_overlong_code() {
        let code = format!("0.00{}", "\"x\"".repeat(2_000));
        let f = number_format(&code);
        assert!(f.is_general());
        assert_eq!(f.code(), code);
        assert_ne!(f, number_format("General"));
    }
}
