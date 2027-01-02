//! Reading the formats sources deliver into query tables: delimited text and workbooks, with what
//! a workbook offers to pick from (its sheets, tables and names).

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::Workbook;
use gridcraft_model::query::{ColType, WorkbookItemKind};

use super::{MAX_COLUMNS, MAX_ROWS, NavItem, QResult, QTable, unique_names};

/// Windows-1252 code points for bytes 0x80-0x9F (the others are Latin-1).
const CP1252: [u32; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019,
    0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
];

// ---------------------------------------------------------------- delimited text

/// Delimited text as raw text fields, `Column1`… (headers are promoted by a later step).
pub fn csv_table(bytes: &[u8], delimiter: Option<&str>, encoding: Option<&str>) -> QResult<QTable> {
    let text = decode(bytes, encoding);
    let delim = match delimiter {
        None | Some("") => None,
        Some(d) if d.eq_ignore_ascii_case("tab") || d == "\\t" => Some('\t'),
        Some(d) => {
            let mut cs = d.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) if c != '"' && c != '\n' && c != '\r' => Some(c),
                _ => return Err(format!("The delimiter must be a single character (got '{d}').")),
            }
        }
    };
    let delim = delim.unwrap_or_else(|| char::from(gridcraft_xlsx::sniff_delimiter(&text, '"')));
    let mut records = gridcraft_xlsx::csv_records(&text, Some(delim), MAX_ROWS + 1, MAX_COLUMNS + 1);
    let too_many = records.len() > MAX_ROWS;
    // Blank lines at the end are not rows (blank lines between rows are).
    while records.last().is_some_and(|r| r.len() == 1 && r.first().is_some_and(String::is_empty)) {
        records.pop();
    }
    let width = records.iter().map(Vec::len).max().unwrap_or(0);
    if too_many || width > MAX_COLUMNS {
        return Err(format!("The text has more than the {MAX_ROWS} rows or {MAX_COLUMNS} columns a query reads."));
    }
    let mut t = QTable::with_columns((1..=width).map(|i| format!("Column{i}")).collect());
    t.comma_separated = delim == ',';
    for rec in records {
        t.push_row(rec.into_iter().map(Value::text).collect());
    }
    for ty in t.types.iter_mut() {
        *ty = ColType::Text;
    }
    Ok(t)
}

/// Text in the File Origin's encoding: `utf-8` (default, BOMs honoured), `utf-16`/`utf-16le`,
/// `utf-16be`, `windows-1252`/`latin1`. `None` detects like Open does.
pub fn decode(bytes: &[u8], encoding: Option<&str>) -> String {
    let enc = encoding.map(|e| e.trim().to_ascii_lowercase().replace('_', "-"));
    let utf16 = |b: &[u8], le: bool| -> String {
        let units = b.as_chunks::<2>().0.iter().map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) });
        char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
    };
    match enc.as_deref() {
        Some("utf-16" | "utf-16le" | "1200") => utf16(bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes), true),
        Some("utf-16be" | "1201") => utf16(bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes), false),
        Some("windows-1252" | "1252" | "latin1" | "iso-8859-1" | "cp1252") => bytes
            .iter()
            .map(|&b| match b {
                0x80..=0x9F => CP1252.get(usize::from(b - 0x80)).and_then(|c| char::from_u32(*c)).unwrap_or('\u{FFFD}'),
                _ => char::from(b),
            })
            .collect(),
        _ => gridcraft_xlsx::decode_text(bytes),
    }
}

// ---------------------------------------------------------------- workbooks

/// The sheets, tables and defined names of a workbook, as Navigator items.
pub fn workbook_items(wb: &Workbook) -> Vec<NavItem> {
    let mut out = Vec::new();
    for t in wb.sheets.iter().flat_map(|s| s.tables.iter()) {
        out.push(NavItem { name: t.name.clone(), kind: "table".into(), detail: format!("{} rows", t.range.height().saturating_sub(1)) });
    }
    for n in wb.names.iter().filter(|n| !n.hidden && n.scope.is_none() && !n.name.starts_with('_')) {
        out.push(NavItem { name: n.name.clone(), kind: "definedName".into(), detail: n.formula.clone() });
    }
    for s in &wb.sheets {
        out.push(NavItem { name: s.name.clone(), kind: "sheet".into(), detail: s.used_range().map(|r| r.a1()).unwrap_or_default() });
    }
    out
}

/// A sheet's used range, a table, or a defined name's range of `wb` as a table. Sheets and names
/// give `Column1`… (Power Query promotes their headers in a later step); tables keep theirs.
pub fn workbook_table(wb: &Workbook, item: &str, kind: WorkbookItemKind) -> QResult<QTable> {
    match kind {
        WorkbookItemKind::Table => {
            let (si, ti) = wb.table(item).ok_or_else(|| format!("The workbook has no table named '{item}'."))?;
            let sh = wb.sheet(si).ok_or("The table's sheet is missing.")?;
            let t = sh.tables.get(ti).ok_or("The table is missing.")?;
            let mut out = QTable::with_columns(t.columns.iter().map(|c| c.name.clone()).collect());
            if let Some(data) = t.data_range() {
                for r in data.start.row..=data.end.row {
                    if out.rows.len() >= MAX_ROWS {
                        break;
                    }
                    out.push_row((data.start.col..=data.end.col).map(|c| sh.value(CellRef::new(r, c))).collect());
                }
                type_by_format(&mut out, wb, sh, data.start);
            }
            Ok(out)
        }
        WorkbookItemKind::Sheet => {
            let si = wb.sheet_index(item).ok_or_else(|| format!("The workbook has no sheet named '{item}'."))?;
            let sh = wb.sheet(si).ok_or("The sheet is missing.")?;
            match sh.used_range() {
                Some(r) => Ok(range_table(wb, sh, r, false)),
                None => Ok(QTable::default()),
            }
        }
        WorkbookItemKind::DefinedName => {
            let n = wb.workbook_name_position(item).and_then(|i| wb.names.get(i)).ok_or_else(|| format!("The workbook has no name '{item}'."))?;
            let (sheet, range) = name_range(wb, &n.formula).ok_or_else(|| format!("The name '{item}' doesn't refer to a range."))?;
            let sh = wb.sheet(sheet).ok_or("The name's sheet is missing.")?;
            Ok(range_table(wb, sh, range, false))
        }
    }
}

/// `Sheet1!$A$1:$C$9` → (sheet index, range).
pub fn name_range(wb: &Workbook, formula: &str) -> Option<(usize, RangeRef)> {
    let f = formula.trim().trim_start_matches('=');
    let (sheet, body) = f.rsplit_once('!')?;
    let sheet = sheet.trim_matches('\'').replace("''", "'");
    let si = wb.sheet_index(&sheet)?;
    let range = RangeRef::parse(&body.replace('$', ""))?;
    Some((si, range))
}

/// A block of cells as a table; `headers` takes the first row as column names.
pub fn range_table(wb: &Workbook, sh: &gridcraft_model::Sheet, r: RangeRef, headers: bool) -> QTable {
    let width = (r.width() as usize).min(MAX_COLUMNS);
    let mut columns: Vec<String> = if headers {
        (0..width).map(|i| sh.value(CellRef::new(r.start.row, r.start.col + i as u32)).display()).collect()
    } else {
        (1..=width).map(|i| format!("Column{i}")).collect()
    };
    for (i, c) in columns.iter_mut().enumerate() {
        if c.is_empty() {
            *c = format!("Column{}", i + 1);
        }
    }
    unique_names(&mut columns);
    let mut t = QTable::with_columns(columns);
    let first = r.start.row + u32::from(headers);
    for row in first..=r.end.row {
        if t.rows.len() >= MAX_ROWS || row < first {
            break;
        }
        t.push_row((0..width).map(|i| sh.value(CellRef::new(row, r.start.col + i as u32))).collect());
    }
    type_by_format(&mut t, wb, sh, CellRef::new(first, r.start.col));
    t
}

/// Gives the columns of `t`, read from the cells at `start`, whose numbers are all formatted as
/// dates, times or percentages that type: in the cell they are only numbers.
fn type_by_format(t: &mut QTable, wb: &Workbook, sh: &gridcraft_model::Sheet, start: CellRef) {
    for (i, ty) in t.types.iter_mut().enumerate() {
        let (mut moments, mut percent, mut any) = (true, true, false);
        // What the formats show, and what the numbers hold.
        let (mut date, mut time, mut whole_days, mut in_a_day) = (false, false, true, true);
        for (r, row) in t.rows.iter().enumerate() {
            let Some(Value::Number(n)) = row.get(i) else { continue };
            let style = sh.style_id(CellRef::new(start.row + r as u32, start.col + i as u32));
            let format = crate::display::parsed(wb.styles.get(style).num_fmt.as_str());
            // A duration (`[h]:mm`) is no moment.
            let shape = format.date_shape(*n);
            any = true;
            moments &= shape.is_some();
            date |= shape.is_some_and(|(date, _)| date);
            time |= shape.is_some_and(|(_, time)| time);
            percent &= format.is_percent();
            whole_days &= n.fract() == 0.0;
            in_a_day &= (0.0..1.0).contains(n);
            if !moments && !percent {
                break;
            }
        }
        *ty = match (moments, percent) {
            (true, _) if any && date && whole_days && !time => ColType::Date,
            (true, _) if any && date => ColType::DateTime,
            (true, _) if any && in_a_day => ColType::Time,
            (_, true) if any => ColType::Percentage,
            _ => *ty,
        };
    }
}
