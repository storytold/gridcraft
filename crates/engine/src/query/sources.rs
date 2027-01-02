//! The Source step: reading each kind of source into a table, what a workbook offers to pick
//! from, and the steps a new query starts with (Promoted Headers, Changed Type).

use gridcraft_core::date::serial_from_ymd;
use gridcraft_core::region::EN_US;
use gridcraft_core::{DateSystem, RangeRef, Region, Value};
use gridcraft_model::query::{ColType, ColumnType, QuerySource, QueryStep, StepOp, WorkbookItemKind};

use super::{EvalCx, NavItem, QResult, QTable, formats, unique_names};

/// Largest file a query reads.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Most files one folder source reads.
const MAX_FOLDER_FILES: usize = 10_000;

/// The column a folder source gives each row's file name in.
const SOURCE_NAME: &str = "Source.Name";

impl EvalCx<'_> {
    /// A file's bytes, read where the workbook's queries and this caller may read files.
    fn file(&self, path: &str) -> QResult<Vec<u8>> {
        self.files.clone()?;
        crate::io::read_file_capped(path, MAX_FILE_BYTES).map_err(|e| e.to_string())
    }

    fn workbook(&self, path: &str) -> QResult<gridcraft_model::Workbook> {
        let bytes = self.file(path)?;
        crate::io::open_bytes(path, &bytes).map(|(wb, _)| wb).map_err(|e| e.to_string())
    }
}

/// Reads a source into a table.
pub fn table(cx: &mut EvalCx<'_>, src: &QuerySource) -> QResult<QTable> {
    match src {
        QuerySource::Csv { path, delimiter, encoding } => {
            let bytes = cx.file(path)?;
            formats::csv_table(&bytes, delimiter.as_deref(), encoding.as_deref())
        }
        QuerySource::Text { text, delimiter } => formats::csv_table(text.as_bytes(), delimiter.as_deref(), None),
        QuerySource::Workbook { path, item, item_kind } => {
            let wb = cx.workbook(path)?;
            formats::workbook_table(&wb, item, *item_kind).map(|t| in_date_system(t, &wb, cx.wb))
        }
        QuerySource::Folder { .. } => folder(cx, src),
        QuerySource::CurrentWorkbook { name } => {
            let wb = cx.wb;
            if wb.table(name).is_some() {
                formats::workbook_table(wb, name, WorkbookItemKind::Table)
            } else if wb.workbook_name_position(name).is_some() {
                let (si, r) = workbook_range(wb, name).ok_or_else(|| format!("The name '{name}' doesn't refer to a range."))?;
                let sh = wb.sheet(si).ok_or("The name's sheet is missing.")?;
                Ok(formats::range_table(wb, sh, r, true))
            } else {
                Err(format!("Couldn't find a table or range named '{name}' in this workbook."))
            }
        }
        QuerySource::Query { name } => cx.evaluate_named(name).map(|t| (*t).clone()),
        QuerySource::Blank => Ok(QTable::default()),
    }
}

/// The cells of the table or the defined name `name` of this workbook.
pub fn workbook_range(wb: &gridcraft_model::Workbook, name: &str) -> Option<(usize, RangeRef)> {
    match wb.table(name) {
        Some((si, ti)) => Some((si, wb.sheet(si)?.tables.get(ti)?.range)),
        None => formats::name_range(wb, &wb.names.get(wb.workbook_name_position(name)?)?.formula),
    }
}

/// The dates of a table from `wb` as `to` counts them.
fn in_date_system(mut t: QTable, wb: &gridcraft_model::Workbook, to: &gridcraft_model::Workbook) -> QTable {
    let day = |sys| serial_from_ymd(sys, 2000, 1, 1);
    let (Some(from), Some(to)) = (day(wb.date_system), day(to.date_system)) else { return t };
    let moved = to - from;
    if moved != 0.0 {
        let dates: Vec<bool> = t.types.iter().map(|ty| matches!(ty, ColType::Date | ColType::DateTime)).collect();
        for (v, _) in t.rows.iter_mut().flat_map(|row| row.iter_mut().zip(&dates)).filter(|(_, date)| **date) {
            if let Value::Number(n) = v {
                *v = Value::number(*n + moved);
            }
        }
    }
    t
}

/// From Folder: the matching files one under the other. One that can't be read fails the query,
/// naming it: a total without that file would look right and be wrong.
fn folder(cx: &EvalCx<'_>, src: &QuerySource) -> QResult<QTable> {
    let QuerySource::Folder { path, extension, headers, delimiter, encoding, sheet } = src else { return Ok(QTable::default()) };
    cx.files.clone()?;
    let ext = extension.as_deref().map(|e| e.trim().trim_start_matches('.')).filter(|e| !e.is_empty()).unwrap_or("csv");
    let wanted = |name: &str| {
        // Hidden files, and the ones Excel (`~$`) and LibreOffice (`.~lock`) leave beside an open one.
        !name.starts_with(['.', '~']) && std::path::Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
    };
    let workbooks = ["xlsx", "xlsm", "xlsb", "xls", "ods"].iter().any(|e| ext.eq_ignore_ascii_case(e));
    let mut out = QTable::with_columns(vec![SOURCE_NAME.to_string()]);
    out.types = vec![ColType::Text];
    let mut any = false;
    // By what they are and not by name: the folder may be reached through a link.
    let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let own = cx.wb.source_path.as_deref().map(real);
    for file in crate::io::list_files(path, MAX_FOLDER_FILES, wanted).map_err(|e| e.to_string())? {
        let file_path = std::path::Path::new(&file);
        // The workbook the query is in may be saved in the same folder: it isn't its own data.
        if own.as_ref().is_some_and(|own| own.file_name() == file_path.file_name() && *own == real(file_path)) {
            continue;
        }
        any = true;
        let failed = |e: String| if e.contains(&file) { e } else { format!("{file}: {e}") };
        let mut t = if workbooks {
            let wb = cx.workbook(&file).map_err(failed)?;
            let item = sheet.clone().or_else(|| wb.sheets.first().map(|sh| sh.name.clone())).unwrap_or_default();
            formats::workbook_table(&wb, &item, WorkbookItemKind::Sheet).map(|t| in_date_system(t, &wb, cx.wb)).map_err(failed)?
        } else {
            formats::csv_table(&cx.file(&file).map_err(failed)?, delimiter.as_deref(), encoding.as_deref()).map_err(failed)?
        };
        out.comma_separated |= t.comma_separated;
        if *headers {
            t = super::steps::promote(t);
        }
        let name = Value::text(file_path.file_name().and_then(std::ffi::OsStr::to_str).unwrap_or_default());
        t.columns.insert(0, SOURCE_NAME.to_string());
        t.types.insert(0, ColType::Text);
        unique_names(&mut t.columns);
        // With the file's name in it a blank line would no longer be a blank row to remove.
        t.rows.retain(|row| row.iter().any(|v| !v.display().trim().is_empty()));
        for row in &mut t.rows {
            row.insert(0, name.clone());
        }
        out = super::steps::append(out, &t).map_err(failed)?;
    }
    if any { Ok(out) } else { Err(format!("The folder {path} has no .{ext} files.")) }
}

/// Everything a source offers to pick from (the Navigator's left side).
pub fn items(cx: &mut EvalCx<'_>, src: &QuerySource) -> QResult<Vec<NavItem>> {
    match src {
        QuerySource::Workbook { path, .. } => {
            let wb = cx.workbook(path)?;
            Ok(formats::workbook_items(&wb))
        }
        QuerySource::CurrentWorkbook { .. } => Ok(formats::workbook_items(cx.wb).into_iter().filter(|i| i.kind != "sheet").collect()),
        _ => Ok(vec![NavItem { name: String::new(), kind: "table".into(), detail: String::new() }]),
    }
}

/// Whether the first row of a raw table looks like column names: all non-empty, distinct text
/// that isn't a number or a date, above at least one row of data.
fn looks_like_headers(t: &QTable, region: &Region, sys: DateSystem) -> bool {
    let Some(first) = t.rows.first() else { return false };
    if t.rows.len() < 2 || first.is_empty() {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    first.iter().all(|v| match v {
        Value::Text(s) => {
            let s = s.trim();
            !s.is_empty()
                && seen.insert(s.to_string())
                && super::types::parse_number(s, region).is_none()
                && super::types::parse_datetime(s, region, sys).is_none()
        }
        _ => false,
    })
}

/// The steps a new query starts with: Promoted Headers where the source gives raw rows whose first
/// row holds names, then Changed Type with the types the first 200 rows suggest. Text is read by
/// the conventions of `region` (`1.234,5` and `31/12/2026` in Spain), which the step keeps, so a
/// refresh reads the file the same way wherever the workbook is opened. Numbers that have a decimal
/// point although `region` writes a comma are read with it, in a step of their own.
pub fn auto_steps(src: &QuerySource, raw: &QTable, region: &Region, sys: DateSystem) -> Vec<QueryStep> {
    let raw_rows = matches!(
        src,
        QuerySource::Csv { .. }
            | QuerySource::Text { .. }
            | QuerySource::Workbook { item_kind: WorkbookItemKind::Sheet | WorkbookItemKind::DefinedName, .. }
    );
    if matches!(src, QuerySource::Blank | QuerySource::Query { .. }) || raw.columns.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    let mut data: Vec<&Vec<Value>> = raw.rows.iter().collect();
    let mut names = raw.columns.clone();
    if raw_rows && looks_like_headers(raw, region, sys) {
        out.push(QueryStep { name: "Promoted Headers".into(), op: StepOp::PromoteHeaders });
        if let Some(first) = raw.rows.first() {
            names = first.iter().enumerate().map(|(i, v)| if v.is_empty() { format!("Column{}", i + 1) } else { v.display() }).collect();
            unique_names(&mut names);
        }
        data.remove(0);
    }
    let point = region.decimal != EN_US.decimal && super::types::has_point_decimals(raw, region);
    let reading = if point { Region { decimal: EN_US.decimal, group: EN_US.group, grouping: EN_US.grouping, ..*region } } else { *region };
    // A workbook's column of numbers or dates with some texts among them stays as it is: as text its
    // numbers wouldn't add up and its dates would read `46056`, and as numbers the texts would go.
    let mixed = |i: usize| {
        let (mut typed, mut texts) = (false, false);
        for v in data.iter().filter_map(|r| r.get(i)) {
            typed |= matches!(v, Value::Number(_) | Value::Bool(_));
            texts |= matches!(v, Value::Text(t) if !t.trim().is_empty() && super::types::parse_number(t, &reading).is_none());
        }
        typed && texts
    };
    let columns: Vec<ColumnType> = names
        .iter()
        .enumerate()
        .filter(|(i, _)| !mixed(*i))
        .filter_map(|(i, n)| {
            let values = data.iter().filter_map(|r| r.get(i));
            Some((ColumnType { column: n.clone(), col_type: super::types::detect(values, &reading, sys) }, raw.types.get(i)?))
        })
        .map(|(mut ct, of_source)| {
            match ct.col_type {
                // A date in a workbook is a number there; only its format says so.
                ColType::Whole | ColType::Number if matches!(of_source, ColType::Date | ColType::DateTime | ColType::Time | ColType::Percentage) => {
                    ct.col_type = *of_source;
                }
                ColType::Any => ct.col_type = ColType::Text,
                // Whole numbers so far: a later row, or a later refresh, may bring decimals, which
                // Whole Number would round away.
                ColType::Whole => ct.col_type = ColType::Number,
                _ => {}
            }
            ct
        })
        .collect();
    let (pointed, rest): (Vec<_>, Vec<_>) = columns.into_iter().partition(|ct| point && ct.col_type == ColType::Number);
    for (name, columns, tag) in [("Changed Type", rest, region.tag), ("Changed Type with Locale", pointed, EN_US.tag)] {
        if !columns.is_empty() {
            out.push(QueryStep { name: name.into(), op: StepOp::ChangeType { columns, locale: Some(tag.to_string()) } });
        }
    }
    out
}
