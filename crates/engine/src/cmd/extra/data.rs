pub(super) mod connections;
mod transform;
use super::{CellRef, EngineError, Json, RangeRef, Result, Session, TableColumn, TotalsFn, Value, bad, edit, json, ok, str_param, target_range};
use gridcraft_model::{Cell, Workbook};

pub(super) fn table_resize(s: &mut Session, p: &Json) -> Result<Json> {
    let r = str_param(p, "range").and_then(RangeRef::parse).ok_or_else(|| bad("table.resize", "missing `range`"))?;
    let d = s.doc()?;
    let si = d.wb.active_sheet();
    let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let ti = match str_param(p, "table") {
        Some(n) => sh.tables.iter().position(|t| t.name.eq_ignore_ascii_case(n)),
        None => sh.tables.iter().position(|t| t.range.contains(d.selection.active)),
    }
    .ok_or_else(|| bad("table.resize", "select a cell in a table"))?;
    edit(s, |cx| {
        let wb = &cx.wb;
        let sheet = wb.sheet(si).ok_or(EngineError::NoDocument)?;
        let t = sheet.tables.get(ti).ok_or_else(|| bad("table", "gone"))?;
        if r.start.row != t.range.start.row || !r.intersects(&t.range) {
            return Err(EngineError::Other(
                "The headers must remain in the same row, and the resulting table range must overlap the original table range.".into(),
            ));
        }
        // Like Excel, the new range can't take in another table, a merged area, a PivotTable or a
        // multi-cell array formula (a spill is fine: it shows #SPILL! inside the table).
        if sheet.tables.iter().enumerate().any(|(i, o)| i != ti && o.range.intersects(&r)) {
            return Err(EngineError::Other("A table can't overlap another table.".into()));
        }
        if sheet.merges.iter().any(|m| m.intersects(&r)) {
            return Err(EngineError::Other("A table can't overlap merged cells.".into()));
        }
        if sheet.pivots.iter().any(|pt| pt.last_range.unwrap_or_else(|| RangeRef::new(pt.anchor, pt.anchor)).intersects(&r)) {
            return Err(EngineError::Other("A table can't overlap a PivotTable report.".into()));
        }
        if sheet.cells.iter().any(|(_, x)| x.formula.as_ref().and_then(|f| f.array).is_some_and(|a| !a.is_single() && a.intersects(&r))) {
            return Err(EngineError::Other("Multi-cell array formulas aren't allowed in tables.".into()));
        }
        // Header text per new column (`None`: empty). Without a header row, a column that stays
        // keeps its name.
        let texts: Vec<Option<String>> = (r.start.col..=r.end.col)
            .map(|c| {
                if !t.header_row {
                    return c.checked_sub(t.range.start.col).and_then(|i| t.columns.get(i as usize)).map(|x| x.name.clone());
                }
                let at = CellRef::new(r.start.row, c);
                let v = sheet.value(at);
                let text = match v.as_text() {
                    Some(x) => x.to_string(),
                    None => crate::display::value_text(wb, sheet, at),
                };
                (!text.trim().is_empty()).then_some(text)
            })
            .collect();
        let names = resized_column_names(&texts);
        let old = t.range;
        let old_cols = t.columns.clone();
        let header_row = t.header_row;
        let mut cols = Vec::with_capacity(names.len());
        for (c, name) in (r.start.col..=r.end.col).zip(&names) {
            // A column that stays keeps its settings (totals, calculated formula): with a header
            // row it's found by name, without one by position.
            let existing = if header_row {
                // A header that was normalized into a generated name keeps the settings of the
                // column at its address, not of whichever column already has that name.
                let raw = texts.get((c - r.start.col) as usize).and_then(|x| x.as_deref());
                if c >= old.start.col && c <= old.end.col && raw != Some(name.as_str()) {
                    old_cols.get((c - old.start.col) as usize)
                } else {
                    old_cols.iter().find(|x| x.name.eq_ignore_ascii_case(name))
                }
            } else if c >= old.start.col && c <= old.end.col {
                old_cols.get((c - old.start.col) as usize)
            } else {
                None
            };
            // Query field identity follows the surviving physical column, even if its header was renamed.
            let query_field_id = c.checked_sub(old.start.col).and_then(|i| old_cols.get(i as usize)).and_then(|x| x.query_field_id);
            cols.push(match existing {
                Some(x) => TableColumn { name: name.clone(), query_field_id, ..x.clone() },
                None => TableColumn {
                    name: name.clone(),
                    totals: TotalsFn::None,
                    totals_label: None,
                    formula: None,
                    unique_name: None,
                    query_field_id,
                    xml: None,
                },
            });
        }
        let sheet = cx.sheet_mut(si)?;
        if header_row {
            // Headers hold constant text: a generated or de-duplicated name is written into its
            // cell, so the header row and the column names never disagree.
            for (c, col) in (r.start.col..=r.end.col).zip(&cols) {
                let at = CellRef::new(r.start.row, c);
                let constant_text = sheet.value(at).as_text() == Some(col.name.as_str()) && sheet.cell(at).is_some_and(|x| x.formula.is_none());
                if !constant_text {
                    let style = sheet.style_id(at);
                    sheet.set_cell(at, Cell { value: Value::text(col.name.as_str()), style, ..Default::default() });
                }
            }
        }
        let t = sheet.tables.get_mut(ti).ok_or_else(|| bad("table", "gone"))?;
        t.columns = cols;
        t.range = r;
        cx.structural = true;
        Ok(Json::Null)
    })
}

/// Unique column names for a resized table, from each column's header text (`None` = empty), the
/// way Excel names them: a repeated header gets the lowest free suffix (`Qty`, `Qty2`, `Qty3`,
/// compared without case), and an empty header continues a `ColumnN` neighbour on its left
/// (`Column3` → `Column4`, or `Column32` when `Column4` is taken) or else takes the lowest free
/// `ColumnN`.
fn resized_column_names(texts: &[Option<String>]) -> Vec<String> {
    use std::collections::{HashMap, HashSet};
    let mut taken: HashSet<String> = HashSet::new();
    let mut next_suffix: HashMap<String, u64> = HashMap::new();
    // The lowest `ColumnN` not yet tried, so many empty headers stay linear.
    let mut lowest = 1u64;
    let mut names: Vec<String> = Vec::with_capacity(texts.len());
    let dedupe = |base: &str, taken: &HashSet<String>, next_suffix: &mut HashMap<String, u64>| {
        let k = next_suffix.entry(base.to_lowercase()).or_insert(2);
        let mut n = base.to_string();
        while taken.contains(&n.to_lowercase()) {
            n = format!("{base}{k}");
            *k = k.saturating_add(1);
        }
        n
    };
    for text in texts {
        let name = match text {
            Some(t) => dedupe(t, &taken, &mut next_suffix),
            None => {
                let left = names.last().and_then(|l| {
                    l.strip_prefix("Column")
                        .filter(|d| !d.starts_with('0') && !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|d| d.parse::<u64>().ok())
                });
                match left {
                    Some(n) => {
                        let cand = format!("Column{}", n.saturating_add(1));
                        if taken.contains(&cand.to_lowercase()) { dedupe(&format!("Column{n}"), &taken, &mut next_suffix) } else { cand }
                    }
                    None => {
                        while taken.contains(&format!("column{lowest}")) {
                            lowest = lowest.saturating_add(1);
                        }
                        format!("Column{lowest}")
                    }
                }
            }
        };
        taken.insert(name.to_lowercase());
        names.push(name);
    }
    names
}

/// Most cells (rows × columns, blanks included) Get Data imports. The rows are built densely
/// before they are written, so a few sparse records or one far-away CSV cell must not expand
/// into a rectangle of billions of slots.
const MAX_IMPORT_CELLS: u64 = 10_000_000;

fn too_many_cells() -> EngineError {
    EngineError::Other(format!("The data is too large to import ({MAX_IMPORT_CELLS} cells at most)."))
}

/// Sheet and table choices for import, without loading any source content into the session.
fn workbook_sources(wb: &Workbook) -> Json {
    let sheets: Vec<_> = wb
        .sheets
        .iter()
        .map(|sheet| {
            let tables: Vec<_> = sheet.tables.iter().map(|t| json!({"name": t.name, "range": t.range.a1()})).collect();
            json!({"name": sheet.name, "range": sheet.used_range().map(|r| r.a1()), "tables": tables})
        })
        .collect();
    json!({"sheets": sheets})
}

struct Source {
    sheet: usize,
    range: RangeRef,
    table_header: bool,
}

fn source_selection(wb: &Workbook, p: &Json) -> Result<Source> {
    let parameter = |key: &str| match p.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(value)) if !value.trim().is_empty() => Ok(Some(value.as_str())),
        _ => Err(bad("data.getData", format!("Expected non-empty text for {key}."))),
    };
    let sheet = parameter("sourceSheet")?
        .map(|name| wb.sheet_index(name).ok_or_else(|| bad("data.getData", format!("No source sheet named '{name}'."))))
        .transpose()?;
    let range = parameter("sourceRange")?;
    if let Some(name) = parameter("sourceTable")? {
        if range.is_some() {
            return Err(bad("data.getData", "Choose either a source table or a range."));
        }
        for (index, sh) in wb.sheets.iter().enumerate() {
            if sheet.is_none_or(|i| i == index)
                && let Some(table) = sh.tables.iter().find(|t| t.name.eq_ignore_ascii_case(name))
            {
                return Ok(Source { sheet: index, range: table.range, table_header: table.header_row });
            }
        }
        return Err(bad("data.getData", format!("No source table named '{name}' in the selection.")));
    }
    let sheet = match sheet {
        Some(index) => index,
        None if wb.sheets.len() == 1 => 0,
        None => return Err(bad("data.getData", "Choose a sourceSheet or sourceTable. Use navigator to list the choices.")),
    };
    let range = match range {
        Some(text) => RangeRef::parse(text).ok_or_else(|| bad("data.getData", "Use an A1 range such as B2:D10 for sourceRange."))?,
        None => wb.sheet(sheet).and_then(|sh| sh.used_range()).ok_or_else(|| EngineError::Other("The source sheet is empty.".into()))?,
    };
    Ok(Source { sheet, range, table_header: false })
}

fn has_dates(wb: &Workbook, source: &Source) -> bool {
    let mut formats = std::collections::HashMap::new();
    wb.sheet(source.sheet).is_some_and(|sh| {
        sh.cells.iter_range(source.range).any(|(_, cell)| {
            cell.value.is_number()
                && *formats.entry(cell.style).or_insert_with(|| crate::display::parsed(wb.styles.get(cell.style).num_fmt.as_str()).is_date())
        })
    })
}

fn check_saved_values(wb: &Workbook, source: &Source, warnings: &mut Vec<String>) -> Result<()> {
    let sh = wb.sheet(source.sheet).ok_or(EngineError::NoDocument)?;
    // Spill children hold no stored cell at all, so scan the spill map too.
    let mut has_data = sh.spill.keys().any(|c| source.range.contains(*c));
    let mut missing = 0;
    for (pos, cell) in sh.cells.iter_range(source.range) {
        // The displayed value: a spill child holds its result in `Sheet.spill`,
        // not in its (empty) stored cell.
        has_data |= !sh.value(pos).is_empty();
        if (cell.formula.is_some() || cell.py.is_some()) && cell.value.is_empty() {
            missing += 1;
        }
    }
    if !has_data {
        return Err(EngineError::Other("The selected cells contain no saved values to import.".into()));
    }
    if missing != 0 {
        warnings.push(format!("{missing} formulas and Python cells had no saved result and were imported as blanks."));
    }
    Ok(())
}

/// A refresh owns only the stated rectangle. A narrower or shorter report clears leftover
/// content in the same undo step. Never expand a neighbouring table or rewrite its headers.
fn replace_values(s: &mut Session, target: &str, read: &Workbook, source: &Source) -> Result<Json> {
    let (name, address) = crate::cmd::split_sheet(target);
    let name = name.ok_or_else(|| bad("replaceRange", "Include the destination sheet, for example Inventory!B2:E50."))?;
    let (a, b) = address.split_once(':').unwrap_or((address, address));
    let parse = |a| CellRef::parse(a).ok_or_else(|| bad("replaceRange", "Use explicit cell addresses such as Inventory!B2:E50."));
    let area = RangeRef::new(parse(a)?, parse(b)?);
    if area.count() > MAX_IMPORT_CELLS {
        return Err(too_many_cells());
    }
    let src = source.range;
    if src.width() > area.width() || src.height() > area.height() {
        return Err(bad("replaceRange", "The source is larger than the replacement area."));
    }
    let written = RangeRef::new(area.start, CellRef::new(area.start.row + src.height() - 1, area.start.col + src.width() - 1));
    let wb = &s.doc()?.wb;
    let sheet = wb.sheet_index(&name).ok_or_else(|| bad("replaceRange", format!("No destination sheet named '{name}'.")))?;
    let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    if sh.visibility != gridcraft_model::Visibility::Visible || sh.is_protected() {
        return Err(bad("replaceRange", "Choose a visible, unprotected destination sheet."));
    }
    if sh.merges.iter().chain(sh.spill_ranges.values()).any(|r| r.intersects(&area))
        || sh.tables.iter().flat_map(|t| [t.header_range(), t.totals_range()]).flatten().any(|r| r.intersects(&area))
    {
        return Err(bad("replaceRange", "The replacement area overlaps merged cells, a spill, table headers or totals."));
    }
    let from = read.sheet(source.sheet).ok_or(EngineError::NoDocument)?;
    crate::cmd::commit(s.doc_mut()?, |cx| {
        let old = cx.before.sheet(sheet).ok_or(EngineError::NoDocument)?;
        for (dest, cell) in old.cells.iter_range(area) {
            if cell.has_content() && !written.contains(dest) {
                cx.sheet_mut(sheet)?.set_value(dest, Value::Empty);
                cx.changed.push((sheet, dest));
            }
        }
        for c in src.iter() {
            let dest = CellRef::new(area.start.row + (c.row - src.start.row), area.start.col + (c.col - src.start.col));
            cx.sheet_mut(sheet)?.set_value(dest, from.value(c));
            cx.changed.push((sheet, dest));
        }
        Ok(())
    })?;
    let mut result = pasted(s, sheet, written)?;
    result["replaced"] = json!(area.a1());
    Ok(result)
}

/// Field choice for a pivot report built from an imported range: the first
/// column in Rows, numeric columns in Values (falling back to a count of
/// the first column when nothing is numeric).
fn pivot_fields(wb: &Workbook, source: &Source) -> Json {
    let Some(sh) = wb.sheet(source.sheet) else { return json!({"rows": [], "values": []}) };
    let columns: Vec<(String, u32)> = (source.range.start.col..=source.range.end.col)
        .filter_map(|c| {
            let header = sh.value(CellRef::new(source.range.start.row, c)).display();
            (!header.trim().is_empty()).then_some((header, c))
        })
        .collect();
    let first = columns.first().map(|(h, _)| h.clone()).unwrap_or_default();
    let numeric: Vec<&str> = columns
        .iter()
        .filter(|(_, c)| (source.range.start.row + 1..=source.range.end.row).any(|r| sh.value(CellRef::new(r, *c)).is_number()))
        .map(|(h, _)| h.as_str())
        .collect();
    let values: Vec<&str> = if numeric.is_empty() { vec![first.as_str()] } else { numeric };
    json!({"rows": [first], "values": values})
}

/// Importing a file copies values only, never executing a source workbook's formulas or macros.
pub(super) fn get_data(s: &mut Session, p: &Json) -> Result<Json> {
    connections::check_one_source(p)?;
    let saved = connections::resolve(&s.doc()?.wb, p)?;
    let p = saved.as_ref().unwrap_or(p);
    let query = !p["queryName"].is_null();
    let preview = p["preview"] == true;
    let advanced = preview || query || !p["steps"].is_null();
    if (advanced && str_param(p, "path").is_none() && str_param(p, "bytes").is_none()) || (advanced && !p["text"].is_null()) {
        return Err(bad("data.getData", "Choose a file to preview, transform or connect."));
    }
    let destinations = ["connectionOnly", "pivotTable", "dataModel"];
    let selected = destinations.iter().filter(|key| p[**key] == true).count();
    if selected > 1 || (selected > 0 && (!p["at"].is_null() || !p["replaceRange"].is_null())) {
        return Err(bad("data.getData", "Choose only one load destination."));
    }
    if selected > 0 && !query {
        return Err(bad("queryName", "This destination needs a query name."));
    }
    if !p["preview"].is_null() && !p["preview"].is_boolean() {
        return Err(bad("preview", "Expected a boolean."));
    }
    use crate::io::FileKind;
    let supplied = str_param(p, "bytes");
    let path = str_param(p, "path");
    // Host-supplied bytes (a downloaded remote file): the format is stated
    // explicitly, since there is no filename to infer it from.
    let (kind, format_ext) = if supplied.is_some() {
        let format = str_param(p, "format").ok_or_else(|| bad("data.getData", "Supplied file bytes need a format."))?;
        let kind = match format.to_ascii_lowercase().as_str() {
            "xlsx" => FileKind::Xlsx,
            "xls" => FileKind::Xls,
            "xlsb" => FileKind::Xlsb,
            "ods" => FileKind::Ods,
            "csv" => FileKind::Csv,
            "tsv" => FileKind::Tsv,
            "json" => FileKind::Json,
            "jsonl" => FileKind::JsonLines,
            "xml" => FileKind::XmlTable,
            "parquet" => FileKind::Parquet,
            _ => return Err(bad("data.getData", "Use a format of xlsx, xls, xlsb, ods, csv, tsv, json, jsonl, xml or parquet.")),
        };
        (Some(kind), format.to_ascii_lowercase())
    } else {
        (path.and_then(FileKind::from_path), String::new())
    };
    if !p["sourceColumns"].is_null() && (kind != Some(FileKind::Parquet) || !p["text"].is_null()) {
        return Err(bad("sourceColumns", "Choose a Parquet file to select columns."));
    }
    let workbook = matches!(kind, Some(FileKind::Xlsx | FileKind::Xls | FileKind::Xlsb | FileKind::Ods | FileKind::Sylk));
    if !p["text"].is_null() && !p["text"].is_string() {
        return Err(bad("data.getData", "Expected a string for text."));
    }
    if workbook && !p["at"].is_null() && !p["sheet"].is_null() {
        return Err(bad("data.getData", "Use a sheet-qualified at address instead of combining at and sheet."));
    }
    let replace = match p.get("replaceRange") {
        Some(Json::String(target)) if workbook && p["text"].is_null() && p["at"].is_null() && p["sheet"].is_null() && p["navigator"] != true => {
            Some(target)
        }
        None | Some(Json::Null) => None,
        _ => return Err(bad("replaceRange", "Use a workbook path and a sheet-qualified range without at, sheet, text or navigator.")),
    };
    let navigate = match p.get("navigator") {
        Some(Json::Bool(value)) => *value,
        None | Some(Json::Null) => false,
        _ => return Err(bad("data.getData", "Expected a boolean for navigator.")),
    };
    if (!workbook || !p["text"].is_null()) && (navigate || ["sourceSheet", "sourceTable", "sourceRange"].iter().any(|key| !p[*key].is_null())) {
        return Err(bad("data.getData", "Workbook selection requires a workbook path."));
    }
    if !p["text"].is_null() {
        return from_csv(s, p);
    }
    let (bytes, read_name) = if let Some(b64) = supplied {
        let bytes = crate::io::base64_decode(b64).ok_or_else(|| bad("data.getData", "The supplied file bytes are not base64."))?;
        (bytes, format!("import.{format_ext}"))
    } else {
        let Some(path) = path else {
            return from_csv(s, p);
        };
        if !advanced && matches!(kind, None | Some(FileKind::Csv | FileKind::Tsv)) {
            return from_csv(s, p);
        }
        (crate::io::read_file(path)?, path.to_owned())
    };
    // File > Open can recover text or an HTML table named .xls. An unattended
    // refresh must never replace a report with a download error page. Plain
    // imports keep the former behavior: a delimited file under a workbook
    // suffix goes to the text reader instead of being refused.
    let selected = advanced
        || supplied.is_some()
        || replace.is_some()
        || navigate
        || ["sourceSheet", "sourceTable", "sourceRange"].iter().any(|key| !p[*key].is_null());
    if workbook {
        // `sniff` reports SYLK as `Csv` (it is text), so a genuine SYLK file is told apart
        // from HTML or delimited text under a `.slk` name by the `ID` record its reader
        // requires. The shared opener tries HTML before SYLK, so this check must gate
        // `selected` calls before the opener ever sees the bytes.
        let sniffed = gridcraft_xlsx::sniff(&bytes);
        let is_sylk = kind == Some(FileKind::Sylk) && bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes).starts_with(b"ID");
        if selected {
            if !matches!(
                sniffed,
                gridcraft_xlsx::Format::Xlsx
                    | gridcraft_xlsx::Format::Xls
                    | gridcraft_xlsx::Format::Xlsb
                    | gridcraft_xlsx::Format::Ods
                    | gridcraft_xlsx::Format::Encrypted
                    | gridcraft_xlsx::Format::LegacyBinary
            ) && !is_sylk
            {
                return Err(bad("data.getData", "Expected a workbook. Use File > Open to inspect a text or HTML report."));
            }
        } else if kind != Some(FileKind::Sylk) && matches!(sniffed, gridcraft_xlsx::Format::Csv | gridcraft_xlsx::Format::Unknown) {
            return from_csv(s, p);
        }
    }
    if kind == Some(FileKind::Json) && !crate::io::json_data(kind, &bytes) {
        return Err(EngineError::Other("Use File > Open for a GridCraft workbook.".into()));
    }
    let (wb, mut warnings) = if p["sourceColumns"].is_null() {
        crate::io::open_bytes_values_only(&read_name, &bytes, s.doc()?.wb.date_system, delimiter_param(p)?)?
    } else {
        #[cfg(target_arch = "wasm32")]
        return Err(bad("sourceColumns", "Use the desktop app for Parquet."));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let columns: Vec<String> =
                serde_json::from_value(p["sourceColumns"].clone()).map_err(|_| bad("sourceColumns", "Expected a list of field names."))?;
            let (wb, report) = gridcraft_parquet::read_owned_columns(bytes, &columns).map_err(|e| bad("sourceColumns", e.to_string()))?;
            (wb, report.warnings)
        }
    };
    if navigate {
        let mut result = workbook_sources(&wb);
        result["warnings"] = json!(warnings);
        return Ok(result);
    }
    let source = source_selection(&wb, p)?;
    let src = source.range;
    if src.count() > MAX_IMPORT_CELLS {
        return Err(too_many_cells());
    }
    // A workbook's serials may lack a date format; other sources mark each date they hold.
    if wb.date_system != s.doc()?.wb.date_system && (workbook || has_dates(&wb, &source)) {
        return Err(EngineError::Other("Use File > Open for a different date system.".into()));
    }
    if workbook {
        check_saved_values(&wb, &source, &mut warnings)?;
    }
    let (wb, source) = transform::apply(wb, source, p, &s.doc()?.wb)?;
    let src = source.range;
    if src.count() > MAX_IMPORT_CELLS {
        return Err(too_many_cells());
    }
    let mut result = if preview {
        let mut result = transform::preview(&wb, &source)?;
        result["warnings"] = json!(warnings);
        return Ok(result);
    } else if query {
        // A pivot report destination loads the data first, then pivots the
        // loaded range. The field choice is inferred from the transformed
        // source: first column in Rows, numeric columns in Values.
        let pivot = (p["pivotTable"] == true).then(|| pivot_fields(&wb, &source));
        if pivot.is_some() || p["dataModel"] == true {
            // One undo step, and no query left behind when its report or model table can't be
            // made, so the same import can be tried again.
            s.grouped("Get Data", |s| {
                let mut loaded = connections::load(s, p, &wb, &source)?;
                let sheet = loaded["sheet"].as_str().unwrap_or_default().replace('\'', "''");
                let range = format!("'{sheet}'!{}", loaded["range"].as_str().unwrap_or_default());
                if let Some(mut params) = pivot {
                    params["source"] = json!(range);
                    params["destination"] = json!("new");
                    loaded["pivot"] = s.execute("insert.pivotTable", params)?;
                } else {
                    // Reports can build from the loaded range by the query's name.
                    s.execute("data.modelAdd", json!({"name": p["queryName"], "query": p["queryName"], "source": range}))?;
                }
                Ok(loaded)
            })?
        } else {
            connections::load(s, p, &wb, &source)?
        }
    } else if let Some(target) = replace {
        replace_values(s, target, &wb, &source)?
    } else if let Some((sheet, cell)) = paste_target(s, p)? {
        let dest = s.doc()?.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
        if dest.visibility != gridcraft_model::Visibility::Visible || dest.is_protected() {
            return Err(bad("at", "Choose a visible, unprotected destination sheet."));
        }
        let range = write_parsed(s, sheet, cell, &wb, source.sheet, src)?;
        pasted(s, sheet, range)?
    } else {
        let name = new_sheet(s, p)?;
        let sheet = s.doc()?.wb.active_sheet();
        write_parsed(s, sheet, CellRef::new(0, 0), &wb, source.sheet, src)?;
        // Formatting arbitrary ranges as tables rewrites the first row as unique text headers.
        if workbook && !source.table_header {
            json!({"sheet":name, "rows":src.height(), "cols":src.width()})
        } else {
            let (result, warning) = as_table(s, name, src.height(), src.width());
            if let Some(warning) = warning {
                warnings.push(warning);
            }
            result
        }
    };
    if !warnings.is_empty() {
        s.ui_requests.push(crate::UiRequest::Message(warnings.join("\n")));
        result["warnings"] = json!(warnings);
    }
    Ok(result)
}

pub(super) fn from_csv(s: &mut Session, p: &Json) -> Result<Json> {
    let bytes = if let Some(t) = str_param(p, "text") {
        t.as_bytes().to_vec()
    } else if let Some(path) = str_param(p, "path") {
        crate::io::read_file(path)?
    } else {
        s.ui_requests.push(crate::UiRequest::Dialog("getData".into(), p.clone()));
        return ok();
    };
    let at = paste_target(s, p)?;
    let delimiter = delimiter_param(p)?;
    let text = String::from_utf8_lossy(&bytes);
    // A JSON array of objects is read as records, unless a separator says the text is delimited.
    // Any other text, such as a copied range whose first field is `[Draft]`, is delimited.
    if delimiter.is_none()
        && let Some(records) = json_records(&text)
    {
        let rows = json_rows(&records)?;
        return write_json_rows(s, p, at, rows);
    }
    // With no separator given (0) the reader picks comma, semicolon or tab by the text. Dates are
    // read as serials of the workbook they go into.
    let opts = gridcraft_xlsx::CsvOptions {
        delimiter: delimiter.unwrap_or(0),
        date_system: s.doc()?.wb.date_system,
        max_used_cells: Some(MAX_IMPORT_CELLS),
        ..Default::default()
    };
    // The cell limit is enforced while parsing, before an oversized file is stored.
    let (wb, report) = gridcraft_xlsx::read_csv_with_report(&bytes, &opts).map_err(|e| match e {
        gridcraft_xlsx::IoError::TooLarge(_) => too_many_cells(),
        e => EngineError::Other(e.to_string()),
    })?;
    // Pasted at a cell, the text covers every field it has, blank ones included (all of them, for
    // text like `,`), so they clear what is under them; it must not lose records or fields past a
    // sheet's last row or column. Imported into a sheet of its own, it is its cells with data.
    let src = match (at, wb.sheet(0).and_then(|sh| sh.used_range())) {
        (Some(_), _) if report.truncated => return Err(EngineError::Other("The text has more rows or columns than a sheet has.".into())),
        (Some(_), _) if report.records > 0 => RangeRef::new(CellRef::new(0, 0), CellRef::new(report.records - 1, report.fields.saturating_sub(1))),
        (None, Some(used)) => used,
        _ => return Err(EngineError::Other("The file is empty.".into())),
    };
    if src.count() > MAX_IMPORT_CELLS {
        return Err(too_many_cells());
    }
    if let Some((sheet, cell)) = at {
        let range = write_parsed(s, sheet, cell, &wb, 0, src)?;
        return pasted(s, sheet, range);
    }
    let name = new_sheet(s, p)?;
    let sheet = s.doc()?.wb.active_sheet();
    write_parsed(s, sheet, CellRef::new(0, 0), &wb, 0, src)?;
    let result = as_table(s, name, src.height(), src.width());
    Ok(warn_partial(s, result))
}

/// The `delimiter` parameter as the byte the CSV reader splits at: one character other than a
/// quote or line break. The reader reads the byte back as a character, so U+0001–U+00FF all work.
/// `None` without one.
fn delimiter_param(p: &Json) -> Result<Option<u8>> {
    let Some(d) = str_param(p, "delimiter") else { return Ok(None) };
    let mut chars = d.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !matches!(c, '\0' | '"' | '\r' | '\n') => match u8::try_from(u32::from(c)) {
            Ok(byte) => Ok(Some(byte)),
            Err(_) => Err(EngineError::Other(format!("The separator can't be `{c}`: use a character such as , ; or |."))),
        },
        _ => Err(EngineError::Other("The separator must be one character, such as , ; or |, and not a quote or line break.".into())),
    }
}

/// Paste Data's `at`: a cell (or a range's top-left cell, as Paste takes a selection) on the sheet
/// it names (`'My Sheet'!C5`), else on the active sheet.
fn paste_target(s: &Session, p: &Json) -> Result<Option<(usize, CellRef)>> {
    let t = match p.get("at") {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::String(t)) => t,
        Some(v) => return Err(bad("at", format!("invalid cell reference `{v}`"))),
    };
    let wb = &s.doc()?.wb;
    let (name, body) = crate::cmd::split_sheet(t);
    let sheet = match name {
        Some(n) => wb.sheet_index(&n).ok_or_else(|| bad("at", format!("no sheet named `{n}`")))?,
        None => wb.active_sheet(),
    };
    let cell =
        CellRef::parse(body).or_else(|| RangeRef::parse(body).map(|r| r.start)).ok_or_else(|| bad("at", format!("invalid cell reference `{t}`")))?;
    Ok(Some((sheet, cell)))
}

fn doesnt_fit() -> EngineError {
    EngineError::Other("The data doesn't fit on the sheet from that cell.".into())
}

/// The records of text that is a JSON array of objects (`[]` included); `None` for any other
/// text, which is read as delimited text.
fn json_records(text: &str) -> Option<Vec<Json>> {
    if !text.trim_start().starts_with('[') {
        return None;
    }
    serde_json::from_str::<Vec<Json>>(text).ok().filter(|arr| arr.iter().all(Json::is_object))
}

/// JSON records as rows: a header row of every key, then one row per object.
fn json_rows(arr: &[Json]) -> Result<Vec<Vec<Json>>> {
    let mut keys: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for o in arr {
        if let Some(m) = o.as_object() {
            for k in m.keys() {
                if !seen.contains(k.as_str()) {
                    // Stop collecting at the column limit.
                    if keys.len() >= gridcraft_core::MAX_COLS as usize {
                        return Err(EngineError::Other("The data has more fields than a sheet has columns.".into()));
                    }
                    seen.insert(k.as_str());
                    keys.push(k.clone());
                }
            }
        }
    }
    if arr.is_empty() {
        return Err(EngineError::Other("Nothing to import.".into()));
    }
    if arr.len() as u64 + 1 > u64::from(gridcraft_core::MAX_ROWS) {
        return Err(EngineError::Other("The data has more rows than a sheet has.".into()));
    }
    if (arr.len() as u64 + 1).saturating_mul(keys.len().max(1) as u64) > MAX_IMPORT_CELLS {
        return Err(too_many_cells());
    }
    let mut out = vec![keys.iter().map(|k| json!(k)).collect::<Vec<_>>()];
    for o in arr {
        out.push(keys.iter().map(|k| o.get(k).cloned().unwrap_or(Json::Null)).collect());
    }
    Ok(out)
}

fn write_json_rows(s: &mut Session, p: &Json, at: Option<(usize, CellRef)>, rows: Vec<Vec<Json>>) -> Result<Json> {
    let h = u32::try_from(rows.len()).map_err(|_| too_many_cells())?;
    let w = u32::try_from(rows.iter().map(Vec::len).max().unwrap_or(1).max(1)).map_err(|_| too_many_cells())?;
    if let Some((sheet, cell)) = at {
        let end = cell.offset(i64::from(h) - 1, i64::from(w) - 1).ok_or_else(doesnt_fit)?;
        s.execute("range.setValues", json!({"range": cell.a1(), "sheet": sheet, "values": rows}))?;
        return pasted(s, sheet, RangeRef::new(cell, end));
    }
    let name = new_sheet(s, p)?;
    s.execute("range.setValues", json!({"range": "A1", "values": rows}))?;
    let result = as_table(s, name, h, w);
    Ok(warn_partial(s, result))
}

/// Writes the CSV reader's cells in `src` to `sheet` from `at`, as a paste replaces cells: each
/// value as the reader typed it, with the number format it gave (a date stays a date, text it
/// kept as text stays text), and a blank field clearing its cell. Returns the range written.
fn write_parsed(s: &mut Session, sheet: usize, at: CellRef, read: &Workbook, source_sheet: usize, src: RangeRef) -> Result<RangeRef> {
    let end = at.offset(i64::from(src.height()) - 1, i64::from(src.width()) - 1).ok_or_else(doesnt_fit)?;
    let from = read.sheet(source_sheet).ok_or(EngineError::NoDocument)?;
    edit(s, |cx| {
        for c in src.iter() {
            let dest = CellRef::new(at.row + (c.row - src.start.row), at.col + (c.col - src.start.col));
            // The displayed saved value, including a spill child's: `cell(c)` alone
            // is empty under a spill. Formatting still comes from the stored cell.
            let value = from.value(c);
            if value.is_empty() {
                cx.sheet_mut(sheet)?.remove_cell(dest);
            } else {
                let mut style = cx.wb.sheet(sheet).map(|sh| sh.style_id(dest)).unwrap_or_default();
                if let Some(cell) = from.cell(c) {
                    let format = &read.styles.get(cell.style).num_fmt;
                    if format.as_str() != "General" {
                        style = cx.wb.styles.derive(style, |st| st.num_fmt = format.clone());
                    }
                }
                cx.sheet_mut(sheet)?.set_cell(dest, Cell { value, formula: None, style, py: None });
            }
            cx.changed.push((sheet, dest));
        }
        Ok(())
    })?;
    Ok(RangeRef::new(at, end))
}

/// After a paste at a cell: its sheet active and the pasted range selected, as Paste leaves them.
fn pasted(s: &mut Session, sheet: usize, range: RangeRef) -> Result<Json> {
    if s.doc()?.wb.active_sheet() != sheet {
        s.execute("sheet.activate", json!({"sheet": sheet}))?;
    }
    s.execute("selection.set", json!({"range": range.a1()}))?;
    let name = s.doc()?.wb.sheet(sheet).map(|sh| sh.name.clone());
    Ok(json!({"sheet": name, "range": range.a1(), "rows": range.height(), "cols": range.width()}))
}

/// A new sheet for an import, named by `sheet` or the file's name when that name is free.
fn new_sheet(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "sheet").map(str::to_string).or_else(|| {
        str_param(p, "path").and_then(|x| std::path::Path::new(x).file_stem().and_then(std::ffi::OsStr::to_str).map(|f| f.chars().take(31).collect()))
    });
    let r = s.execute("home.insertSheet", json!({"name": name})).or_else(|_| s.execute("home.insertSheet", json!({})))?;
    Ok(r["name"].clone())
}

/// The imported block at A1 of the new sheet as a table with a header row, its columns fitted.
/// When table creation fails (a generated name already taken, say) the data is still imported:
/// the caller reports it as a warning and the result says no table was made, instead of
/// returning ordinary success for a partial import.
/// Attaches an `as_table` warning to its result and queues it as a message,
/// for callers with no warnings channel of their own.
fn warn_partial(s: &mut Session, (mut result, warning): (Json, Option<String>)) -> Json {
    if let Some(warning) = warning {
        s.ui_requests.push(crate::UiRequest::Message(warning.clone()));
        result["warnings"] = json!([warning]);
    }
    result
}

fn as_table(s: &mut Session, name: Json, rows: u32, cols: u32) -> (Json, Option<String>) {
    let range = RangeRef::new(CellRef::new(0, 0), CellRef::new(rows.saturating_sub(1), cols.saturating_sub(1)));
    let warning = match s.execute("insert.table", json!({"range": range.a1(), "header": true})) {
        Ok(_) => None,
        Err(e) => Some(format!("The data was imported, but the table could not be created: {e}")),
    };
    let _ = s.execute("home.autofitColumnWidth", json!({"cols": RangeRef::cols(0, cols.saturating_sub(1)).a1()}));
    let mut result = json!({"sheet": name, "rows": rows, "cols": cols});
    if warning.is_some() {
        result["table"] = json!(false);
    }
    (result, warning)
}

pub(super) fn from_table_range(s: &mut Session, p: &Json) -> Result<Json> {
    let r = target_range(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let r = if r.is_single() { crate::selection::current_region(sh, r.start) } else { r };
    let text = crate::display::range_text(&d.wb, d.wb.active_sheet(), r);
    from_csv(s, &json!({"text": text, "delimiter": "\t", "sheet": format!("{} (2)", sh.name).chars().take(31).collect::<String>()}))
}

pub(super) fn queries(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    Ok(Json::Array(
        d.wb.sheets
            .iter()
            .flat_map(|sh| {
                sh.tables
                    .iter()
                    .map(move |t| json!({"name": t.name, "sheet": sh.name, "range": t.range.a1(), "rows": t.range.height().saturating_sub(1)}))
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    fn s() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        s
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn workbook_navigation_and_value_import_keep_the_source_separate() {
        use gridcraft_core::{CellRef, Value};
        let mut report = s();
        report.execute("home.insertSheet", json!({"name":"Report"})).unwrap();
        report.execute("range.setValues", json!({"range":"B2","values":[["Qty","Price"],[3,7],[4,8]]})).unwrap();
        report.execute("insert.table", json!({"range":"B2:C4","name":"Items","header":true})).unwrap();
        report.execute("cell.set", json!({"cell":"E3","input":"=B3*C3"})).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.xlsx");
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&report.doc().unwrap().wb).unwrap()).unwrap();

        let mut dest = s();
        let nav = dest.execute("data.getData", json!({"path":path,"navigator":true})).unwrap();
        let source = nav["sheets"].as_array().unwrap().iter().find(|v| v["name"] == "Report").unwrap();
        assert_eq!(source["tables"][0], json!({"name":"Items","range":"B2:C4"}));
        for choice in [
            json!({"path":path}),
            json!({"path":path,"sourceSheet":"Sheet1","sourceTable":"Items"}),
            json!({"path":path,"sourceTable":"Items","sourceRange":"B2"}),
            json!({"path":path,"sourceSheet":"Report","sourceRange":"A1:XFD1048576"}),
            json!({"path":path,"sourceSheet":"Report","sourceRange":"F7"}),
        ] {
            assert!(dest.execute("data.getData", choice).is_err());
        }
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), 1);
        dest.execute("data.getData", json!({"path":path,"sourceSheet":"Report","sourceRange":"B3:E3","at":"C5"})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        let at = |a1| CellRef::parse(a1).unwrap();
        assert_eq!(sh.value(at("C5")), Value::Number(3.));
        assert_eq!(sh.value(at("F5")), Value::Number(21.));
        assert!(sh.cell(at("F5")).unwrap().formula.is_none());
        dest.execute("data.getData", json!({"path":path,"sourceTable":"Items","sheet":"Inventory"})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.name, "Inventory");
        assert_eq!(sh.tables[0].range.a1(), "A1:B3");
        assert_eq!(sh.value(at("B3")), Value::Number(8.));
        dest.execute("data.getData", json!({"path":path,"sourceSheet":"Report","sourceRange":"B3:C4"})).unwrap();
        assert_eq!(dest.doc().unwrap().wb.active().unwrap().value(at("A1")), Value::Number(3.));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn workbook_refresh_clears_only_the_reserved_area_and_rejects_overflow() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.xlsx");
        let mut report = s();
        report.execute("range.setValues", json!({"range":"A1","values":[[5,6],[7,8]]})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&report.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        dest.execute("home.insertSheet", json!({"name":"Stock List"})).unwrap();
        dest.execute("range.setValues", json!({"range":"A1","values":[[1,2,3,4],[5,6,7,8],[9,10,11,12],[13,14,15,16]]})).unwrap();
        let at = |a1| CellRef::parse(a1).unwrap();
        let before = dest.doc().unwrap().wb.clone();
        assert!(dest.execute("data.getData", json!({"path":path,"at":"B2","sheet":"Sheet1"})).is_err());
        assert_eq!(dest.doc().unwrap().wb, before);
        let failed = dir.path().join("report.xls");
        std::fs::write(&failed, "<html><table><tr><td>Unavailable</td></tr></table></html>").unwrap();
        assert!(dest.execute("data.getData", json!({"path":failed,"replaceRange":"'Stock List'!B2:C3"})).is_err());
        assert_eq!(dest.doc().unwrap().wb, before);
        for target in ["B2:C3", "'Stock List'!B2:B3", "'Stock List'!B:C", "'Stock List'!B2:C2"] {
            assert!(dest.execute("data.getData", json!({"path":path,"replaceRange":target})).is_err());
            assert_eq!(dest.doc().unwrap().wb, before);
        }
        dest.execute("data.getData", json!({"path":path,"text":null,"replaceRange":"'Stock List'!B2:C3","sourceRange":"A1"})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(at("B2")), Value::Number(5.));
        for cell in ["B3", "C2", "C3"] {
            assert_eq!(sh.value(at(cell)), Value::Empty);
        }
        for cell in ["A2", "B1", "D3", "C4"] {
            assert_eq!(sh.value(at(cell)), before.active().unwrap().value(at(cell)));
        }
        dest.execute("edit.undo", json!({})).unwrap();
        for cell in ["B2", "B3", "C2", "C3"] {
            assert_eq!(dest.doc().unwrap().wb.active().unwrap().value(at(cell)), before.active().unwrap().value(at(cell)));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn workbook_macro_rereads_the_report_after_approval() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.xlsx");
        let write = |values: serde_json::Value| {
            let mut report = s();
            report.execute("range.setValues", json!({"range":"A1","values":values})).unwrap();
            std::fs::write(&path, gridcraft_xlsx::write_xlsx(&report.doc().unwrap().wb).unwrap()).unwrap();
        };
        write(json!([[3], [7]]));
        let mut dest = s();
        dest.execute("home.insertSheet", json!({"name":"Inventory"})).unwrap();
        dest.execute(
            "macro.save",
            json!({"macro":{
                "name":"RefreshStock",
                "permissions":["data.getData"],
                "steps":[{"command":"data.getData","params":{"path":path,"sourceSheet":"Sheet1","replaceRange":"Inventory!B2:B3"}}]
            }}),
        )
        .unwrap();
        assert!(dest.execute("macro.run", json!({"name":"RefreshStock"})).is_err());
        dest.execute("macro.run", json!({"name":"RefreshStock","approve":true})).unwrap();
        let at = |a1| CellRef::parse(a1).unwrap();
        assert_eq!(dest.doc().unwrap().wb.active().unwrap().value(at("B3")), Value::Number(7.));
        write(json!([[9]]));
        dest.execute("macro.run", json!({"name":"RefreshStock","overwrite":true})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(at("B2")), Value::Number(9.));
        assert_eq!(sh.value(at("B3")), Value::Empty);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn overwrite_consent_is_refused_when_the_workbook_changed_since_the_question() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.xlsx");
        let mut report = s();
        report.execute("range.setValues", json!({"range": "A1", "values": [[3], [7]]})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&report.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        dest.execute("home.insertSheet", json!({"name": "Inventory"})).unwrap();
        // Data already sits in the reserved block, so the run asks first.
        dest.execute("range.setValues", json!({"range": "Inventory!B2", "values": [[1], [2]]})).unwrap();
        dest.execute(
            "macro.save",
            json!({"macro":{
                "name": "RefreshStock",
                "permissions": ["data.getData"],
                "steps": [{"command": "data.getData", "params": {"path": path, "sourceSheet": "Sheet1", "replaceRange": "Inventory!B2:B3"}}]
            }}),
        )
        .unwrap();
        let ask = dest.execute("macro.run", json!({"name": "RefreshStock", "approve": true})).unwrap_err();
        assert!(ask.to_string().contains("confirm:"), "{ask}");
        let asked = dest.overwrite_question_id(dest.doc().unwrap().uid, "RefreshStock").unwrap();
        // The workbook changes while the question is open: Overwrite is
        // refused instead of clearing the new data sight unseen.
        dest.execute("cell.set", json!({"cell": "Inventory!B2", "input": "99"})).unwrap();
        let again = dest
            .execute(
                "macro.run",
                json!({"name": "RefreshStock", "approve": true, "onConflict": "overwrite", "confirmReply": true, "confirmId": asked}),
            )
            .unwrap_err();
        assert!(again.to_string().contains("no longer current"), "{again}");
        assert_eq!(
            dest.doc()
                .unwrap()
                .wb
                .sheet_index("Inventory")
                .and_then(|i| dest.doc().unwrap().wb.sheet(i))
                .unwrap()
                .value(CellRef::parse("B2").unwrap()),
            Value::Number(99.0)
        );
        // Consent given for the current state runs the refresh.
        dest.execute("macro.run", json!({"name": "RefreshStock", "approve": true})).unwrap_err();
        let uid = dest.doc().unwrap().uid;
        let confirm_id = dest.overwrite_question_id(uid, "RefreshStock").unwrap();
        dest.execute(
            "macro.run",
            json!({"name": "RefreshStock", "approve": true, "onConflict": "overwrite", "confirmReply": true, "confirmId": confirm_id}),
        )
        .unwrap();
        assert_eq!(
            dest.doc()
                .unwrap()
                .wb
                .sheet_index("Inventory")
                .and_then(|i| dest.doc().unwrap().wb.sheet(i))
                .unwrap()
                .value(CellRef::parse("B2").unwrap()),
            Value::Number(3.0)
        );
    }

    #[test]
    fn pasted_text_keeps_its_place_formats_and_sheet() {
        use gridcraft_core::{CellRef, Value};
        let mut s = s();
        s.execute("cell.set", json!({"cell": "B2", "input": "old"})).unwrap();
        // Another sheet is active when the paste aimed at Sheet1 runs.
        s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
        // A separator rules out JSON (`[Draft]` is a field), and the blank first field keeps the
        // rest one column right of `at`.
        let text = "\t[Draft]\t2026-01-15\n\t\t15%";
        s.execute("data.fromTextCsv", json!({"text": text, "delimiter": "\t", "at": "Sheet1!B2"})).unwrap();
        let d = s.doc().unwrap();
        let sh = d.wb.active().unwrap();
        assert_eq!(sh.name, "Sheet1", "the paste shows its sheet");
        let at = |a1: &str| CellRef::parse(a1).unwrap();
        assert_eq!(sh.value(at("B2")), Value::Empty, "a blank field clears what was there");
        assert_eq!(sh.value(at("C2")), Value::text("[Draft]"));
        for a1 in ["D2", "D3"] {
            assert!(matches!(sh.value(at(a1)), Value::Number(_)), "{a1}");
            assert_ne!(d.wb.styles.get(sh.style_id(at(a1))).num_fmt.as_str(), "General", "{a1} keeps the format the reader gave it");
        }
        let other = d.wb.sheet(d.wb.sheet_index("Other").unwrap()).unwrap();
        assert!(other.used_range().is_none(), "the active sheet at OK is left alone");
    }

    #[test]
    fn a_paste_clears_under_trailing_blanks_and_dates_follow_the_workbooks_date_system() {
        use gridcraft_core::{CellRef, DateSystem, Value};
        let at = |a1: &str| CellRef::parse(a1).unwrap();
        let pasted = |system: DateSystem| {
            let mut s = s();
            std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).date_system = system;
            s.execute("range.setValues", json!({"range": "B1", "values": [["x", "y"], ["z", "w"]]})).unwrap();
            // The second field and the second record are blank: they clear C1 and B2:C2.
            s.execute("data.fromTextCsv", json!({"text": "2026-01-15,\n,\n", "delimiter": ",", "at": "B1"})).unwrap();
            let sh = s.doc().unwrap().wb.active().unwrap().clone();
            for a1 in ["C1", "B2", "C2"] {
                assert_eq!(sh.value(at(a1)), Value::Empty, "{a1}");
            }
            match sh.value(at("B1")) {
                Value::Number(n) => n,
                v => panic!("{v:?}"),
            }
        };
        // The same day is 1,462 serials lower in the 1904 date system.
        assert_eq!(pasted(DateSystem::D1900) - pasted(DateSystem::D1904), 1462.0);

        // Text of blank fields only clears the cells it covers.
        let mut s = s();
        s.execute("range.setValues", json!({"range": "B1", "values": [["x", "y", "z"]]})).unwrap();
        s.execute("data.fromTextCsv", json!({"text": ",", "delimiter": ",", "at": "B1"})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!((sh.value(at("B1")), sh.value(at("C1"))), (Value::Empty, Value::Empty));
        assert_eq!(sh.value(at("D1")), Value::text("z"), "past the text's two fields");
    }

    #[test]
    fn a_paste_with_more_records_or_fields_than_a_sheet_has_is_refused() {
        use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, Value};
        let mut s = s();
        s.execute("cell.set", json!({"cell": "A1", "input": "old"})).unwrap();
        // One record per line break, so a record past the last row; then a field past the last column.
        let long = format!("new{}", "\n".repeat(MAX_ROWS as usize + 1));
        let wide = format!("new{}", ",".repeat(MAX_COLS as usize));
        for text in [long, wide] {
            let err = s.execute("data.fromTextCsv", json!({"text": text, "delimiter": ",", "at": "A1"})).expect_err("too large");
            assert!(err.to_string().contains("more rows or columns"), "{err}");
            let sh = s.doc().unwrap().wb.active().unwrap();
            assert_eq!(sh.value(CellRef::parse("A1").unwrap()), Value::text("old"), "nothing is written");
        }
        // A record exactly as wide as the sheet fits.
        let fits = format!("new{}x", ",".repeat(MAX_COLS as usize - 1));
        s.execute("data.fromTextCsv", json!({"text": fits, "delimiter": ",", "at": "A1"})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::new(0, MAX_COLS - 1)), Value::text("x"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn saved_query_loads_to_a_new_sheet_and_refreshes_in_place() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let write_source = |values: serde_json::Value| {
            let mut src = s();
            src.execute("range.setValues", json!({"range": "A1", "values": values})).unwrap();
            std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        };
        write_source(json!([["Region", "Qty"], ["East", 3], ["West", 4]]));
        let mut dest = s();
        let loaded = dest.execute("data.getData", json!({"path": path, "queryName": "Sales", "sourceRange": "A1:B3"})).unwrap();
        assert_eq!(loaded["sheet"], json!("Sales"));
        let queries = dest.execute("data.queries", json!({})).unwrap();
        assert_eq!(queries["queries"].as_array().map(Vec::len), Some(1));
        assert_eq!(queries["queries"][0]["name"], json!("Sales"));
        let at = |a1| CellRef::parse(a1).unwrap();
        assert_eq!(
            dest.doc().unwrap().wb.sheet_index("Sales").map(|i| dest.doc().unwrap().wb.sheet(i).unwrap().value(at("B3"))),
            Some(Value::Number(4.))
        );
        // A second load without refreshQuery must not silently reuse the name.
        assert!(dest.execute("data.getData", json!({"path": path, "queryName": "Sales", "sourceRange": "A1:B3"})).is_err());
        // A refresh must confirm the saved path.
        assert!(dest.execute("data.getData", json!({"path": "/elsewhere/sales.xlsx", "refreshQuery": "Sales"})).is_err());
        write_source(json!([["Region", "Qty"], ["East", 9], ["West", 30]]));
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "Sales"})).unwrap();
        assert_eq!(
            dest.doc().unwrap().wb.sheet_index("Sales").map(|i| dest.doc().unwrap().wb.sheet(i).unwrap().value(at("B2"))),
            Some(Value::Number(9.))
        );
        // A manual edit of the loaded area blocks refresh instead of being overwritten.
        dest.execute("cell.set", json!({"cell": "Sales!B2", "input": "99"})).unwrap();
        assert!(dest.execute("data.getData", json!({"path": path, "refreshQuery": "Sales"})).is_err());
        // Connection-only queries save without touching sheets.
        let sheets = dest.doc().unwrap().wb.sheets.len();
        dest.execute("data.getData", json!({"path": path, "queryName": "Sales link", "connectionOnly": true})).unwrap();
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), sheets);
        // Removing a query keeps its data.
        dest.execute("data.removeQuery", json!({"name": "Sales"})).unwrap();
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), sheets);
        assert_eq!(dest.execute("data.queries", json!({})).unwrap()["queries"].as_array().map(Vec::len), Some(1));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_changed_workbook_format_cannot_turn_refresh_or_preview_into_a_plain_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let mut src = s();
        src.execute("range.setValues", json!({"range":"A1","values":[["Qty"],[3]]})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        dest.execute("data.getData", json!({"path":path,"queryName":"Sales"})).unwrap();
        let before = dest.doc().unwrap().wb.clone();
        std::fs::write(&path, "Qty,Price\n9,10").unwrap();
        for params in [json!({"path":path,"preview":true}), json!({"path":path,"refreshQuery":"Sales"})] {
            assert!(dest.execute("data.getData", params).is_err());
            assert_eq!(before, dest.doc().unwrap().wb);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn queries_list_dependencies_before_the_queries_that_read_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let mut src = s();
        src.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Qty"], ["East", 3], ["West", 4]]})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        // Saved in reverse dependency order: Second first, then its source Base.
        dest.execute("data.getData", json!({"path": path, "queryName": "Second", "sourceRange": "A1:B3"})).unwrap();
        dest.execute("data.getData", json!({"path": path, "queryName": "Base", "sourceRange": "A1:B3"})).unwrap();
        // Give Second an append step reading Base's sheet; refreshing it now works.
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "Second", "steps": [{"op": "append", "sheet": "BASE"}]})).unwrap();
        let listed = dest.execute("data.queries", json!({})).unwrap();
        let names: Vec<_> = listed["queries"].as_array().unwrap().iter().filter_map(|q| q["name"].as_str()).collect();
        assert_eq!(names, ["Base", "Second"], "{listed}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pivot_destination_loads_the_query_and_pivots_the_loaded_range() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let mut src = s();
        src.execute(
            "range.setValues",
            json!({"range": "A1", "values": [["Region", "Qty", "Price"], ["East", 3, 3], ["East", 2, 5], ["West", 4, 8]]}),
        )
        .unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        for options in [
            json!({"path":path,"pivotTable":true}),
            json!({"path":path,"queryName":"May's Sales","pivotTable":true,"dataModel":true}),
            json!({"path":path,"queryName":"May's Sales","connectionOnly":true,"pivotTable":true}),
        ] {
            assert!(dest.execute("data.getData", options).is_err());
            assert_eq!(dest.doc().unwrap().wb.sheets.len(), 1);
        }
        let loaded =
            dest.execute("data.getData", json!({"path": path, "queryName": "May's Sales", "sourceRange": "A1:C4", "pivotTable": true})).unwrap();
        assert_eq!(loaded["sheet"], json!("May's Sales"));
        assert_eq!(loaded["pivot"]["source"], json!("'May''s Sales'!A1:C4"));
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), 3, "data sheet plus pivot sheet");
        let pivot_sheet = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(pivot_sheet.pivots.len(), 1);
        assert_eq!(pivot_sheet.pivots[0].rows.len(), 1, "first column in Rows");
        assert_eq!(pivot_sheet.pivots[0].values.len(), 2, "numeric columns in Values");
        // Refreshing the query reloads its data without inserting another pivot.
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "May's Sales"})).unwrap();
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), 3);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_failed_pivot_destination_leaves_no_query_and_a_good_one_is_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        let mut dest = s();
        let before = dest.doc().unwrap().wb.clone();
        let load = json!({"path": path, "queryName": "Sales", "pivotTable": true});
        std::fs::write(&path, "Region,,Qty\nEast,x,3\n").unwrap();
        assert!(dest.execute("data.getData", load.clone()).is_err());
        assert_eq!(dest.doc().unwrap().wb, before);
        std::fs::write(&path, "Region,Area,Qty\nEast,x,3\n").unwrap();
        dest.execute("data.getData", load).unwrap();
        dest.execute("edit.undo", json!({})).unwrap();
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn imports_follow_the_workbooks_date_system_unless_they_hold_serials_of_the_other() {
        use gridcraft_core::DateSystem;
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let csv = file("dates.csv", b"When\n2026-01-02\n");
        let records = file("rows.json", br#"[{"Qty":3}]"#);
        let mut table = s();
        table.execute("range.setValues", json!({"range":"A1","values":[["Qty"],[3]]})).unwrap();
        let plain = file("plain.parquet", &gridcraft_parquet::write(table.doc().unwrap().wb.active().unwrap()).unwrap());
        let load = |system: DateSystem, path: &std::path::Path| {
            let mut dest = s();
            std::sync::Arc::make_mut(&mut dest.doc_mut().unwrap().wb).date_system = system;
            dest.execute("data.getData", json!({"path": path, "queryName": "In"})).unwrap();
            match dest.doc().unwrap().wb.active().unwrap().value(super::CellRef::new(1, 0)) {
                gridcraft_core::Value::Number(n) => n,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(load(DateSystem::D1900, &csv) - load(DateSystem::D1904, &csv), 1462.0);
        assert_eq!(load(DateSystem::D1904, &records), 3.0);
        assert_eq!(load(DateSystem::D1904, &plain), 3.0);
        // A workbook's serials count from its own epoch, whatever their format.
        let book = file("book.xlsx", &gridcraft_xlsx::write_xlsx(&table.doc().unwrap().wb).unwrap());
        let mut dest = s();
        std::sync::Arc::make_mut(&mut dest.doc_mut().unwrap().wb).date_system = DateSystem::D1904;
        assert!(dest.execute("data.getData", json!({"path": book, "queryName": "In"})).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_chosen_delimiter_applies_to_the_preview_the_query_and_its_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rows.tsv");
        std::fs::write(&path, "Name,Qty\nEast,3\n").unwrap();
        let mut dest = s();
        let preview = dest.execute("data.getData", json!({"path": path, "delimiter": ",", "preview": true})).unwrap();
        assert_eq!(preview["cols"], 2, "{preview}");
        dest.execute("data.getData", json!({"path": path, "delimiter": ",", "queryName": "Rows"})).unwrap();
        std::fs::write(&path, "Name,Qty\nEast,7\n").unwrap();
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "Rows"})).unwrap();
        let wb = &dest.doc().unwrap().wb;
        let sheet = wb.sheet(wb.sheet_index("Rows").unwrap()).unwrap();
        assert_eq!(sheet.value(gridcraft_core::CellRef::parse("B2").unwrap()), gridcraft_core::Value::Number(7.0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_query_reads_a_report_that_shares_a_sheet_with_another_query() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        std::fs::write(&path, "Region,Qty\nEast,3\n").unwrap();
        let mut dest = s();
        dest.execute("data.getData", json!({"path": path, "queryName": "Base"})).unwrap();
        dest.execute("data.getData", json!({"path": path, "queryName": "Reader", "steps": [{"op": "append", "sheet": "Base"}]})).unwrap();
        let reads_report = |s: &mut Session| {
            let listed = s.execute("data.queries", json!({})).unwrap();
            listed["queries"].as_array().unwrap().iter().find(|q| q["name"] == "Reader").unwrap()["readsReport"] == true
        };
        assert!(!reads_report(&mut dest));
        dest.execute("insert.pivotTable", json!({"source": "Base!A1:B2", "destination": "Base!A8", "rows": ["Region"], "values": ["Qty"]})).unwrap();
        assert!(reads_report(&mut dest));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_query_that_reads_its_own_results_is_not_refreshed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        std::fs::write(&path, "Region,Qty\nEast,3\n").unwrap();
        let mut dest = s();
        let append = |sheet: &str| json!([{"op": "append", "sheet": sheet}]);
        dest.execute("data.getData", json!({"path": path, "queryName": "A"})).unwrap();
        dest.execute("data.getData", json!({"path": path, "queryName": "B", "steps": append("A")})).unwrap();
        // A reading B, which reads A.
        let before = dest.doc().unwrap().wb.clone();
        assert!(dest.execute("data.getData", json!({"path": path, "refreshQuery": "A", "steps": append("b")})).is_err());
        // Nor may a new query load onto the sheet it reads.
        assert!(dest.execute("data.getData", json!({"path": path, "queryName": "C", "at": "A!E1", "steps": append("A")})).is_err());
        assert_eq!(dest.doc().unwrap().wb, before);
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "B"})).unwrap();
        // A query outside a cycle that reads into it can't get fresh values either.
        dest.execute("data.getData", json!({"path": path, "queryName": "D", "steps": append("A")})).unwrap();
        let mut saved = super::connections::definitions(&dest.doc().unwrap().wb).unwrap();
        saved.iter_mut().find(|q| q["name"] == "A").unwrap()["steps"] = append("B");
        crate::cmd::stash::set_json(std::sync::Arc::make_mut(&mut dest.doc_mut().unwrap().wb), "file_queries", &json!(saved)).unwrap();
        assert!(dest.execute("data.getData", json!({"path": path, "refreshQuery": "D"})).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn queries_refresh_with_displayed_precision_and_after_their_sheets_are_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let mut src = s();
        src.execute("range.setValues", json!({"range": "A1", "values": [["Qty"], [1.234]]})).unwrap();
        src.execute("home.numberFormat", json!({"range": "A2", "code": "0.00"})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        dest.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
        dest.execute("data.getData", json!({"path": path, "queryName": "Base"})).unwrap();
        dest.execute("data.getData", json!({"path": path, "queryName": "Both", "steps": [{"op": "append", "sheet": "Base"}]})).unwrap();
        for (old, new) in [("Base", "It's first"), ("Both", "Second")] {
            dest.execute("sheet.rename", json!({"sheet": old, "name": new})).unwrap();
        }
        for name in ["Base", "Both"] {
            dest.execute("data.getData", json!({"path": path, "refreshQuery": name})).unwrap();
        }
        let wb = &dest.doc().unwrap().wb;
        let sheet = wb.sheet(wb.sheet_index("Second").unwrap()).unwrap();
        assert_eq!(sheet.value(super::CellRef::new(1, 0)), gridcraft_core::Value::Number(1.23));
        assert_eq!(sheet.value(super::CellRef::new(2, 0)), gridcraft_core::Value::Number(1.23));
        // An edit by hand still stops the refresh.
        dest.execute("cell.set", json!({"cell": "Second!A2", "input": "9"})).unwrap();
        assert!(dest.execute("data.getData", json!({"path": path, "refreshQuery": "Both"})).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn data_model_destination_registers_the_loaded_range() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let mut src = s();
        src.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Qty"], ["East", 3], ["West", 4]]})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        let loaded = dest.execute("data.getData", json!({"path": path, "queryName": "Sales", "dataModel": true})).unwrap();
        assert_eq!(loaded["sheet"], json!("Sales"));
        let tables = dest.execute("data.modelList", json!({})).unwrap()["tables"].clone();
        assert_eq!(tables.as_array().map(Vec::len), Some(1));
        assert_eq!(tables[0]["name"], json!("Sales"));
        assert_eq!(tables[0]["source"], json!("'Sales'!A1:B3"));
        // A new row must join the model without registering a second table.
        src.execute("range.setValues", json!({"range":"A4", "values":[["South", 8]]})).unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "Sales"})).unwrap();
        let tables = dest.execute("data.modelList", json!({})).unwrap()["tables"].clone();
        assert_eq!(tables.as_array().map(Vec::len), Some(1));
        assert_eq!(tables[0]["source"], json!("'Sales'!A1:B4"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_model_table_does_not_follow_a_later_query_of_the_same_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        std::fs::write(&path, "Region,Qty\nEast,3\n").unwrap();
        let import = json!({"path": path, "queryName": "Sales", "dataModel": true});
        let mut dest = s();
        dest.execute("data.getData", import.clone()).unwrap();
        // A second query can't take the table's name, and leaves nothing behind.
        dest.execute("data.removeQuery", json!({"name": "Sales"})).unwrap();
        dest.execute("home.deleteSheet", json!({"sheet": "Sales"})).unwrap();
        dest.execute("data.getData", json!({"path": path, "queryName": "Sales"})).unwrap();
        let tables = |s: &mut Session| s.execute("data.modelList", json!({})).unwrap()["tables"].clone();
        assert_eq!(tables(&mut dest)[0]["missingQuery"], json!(true), "same name and place, another query");
        // Importing to the model again replaces the table.
        dest.execute("data.removeQuery", json!({"name": "Sales"})).unwrap();
        dest.execute("home.deleteSheet", json!({"sheet": "Sales"})).unwrap();
        dest.execute("data.getData", import).unwrap();
        assert_eq!(tables(&mut dest).as_array().map(Vec::len), Some(1));
        assert!(tables(&mut dest)[0]["missingQuery"].is_null());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_import_whose_model_table_fails_can_be_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        std::fs::write(&path, "Region,Qty\nEast,3\n").unwrap();
        let import = json!({"path": path, "queryName": "Sales", "dataModel": true});
        let mut dest = s();
        dest.execute("range.setValues", json!({"range": "A1", "values": [["Old"], [1]]})).unwrap();
        dest.execute("data.modelAdd", json!({"name": "Sales", "source": "A1:A2"})).unwrap();
        let before = dest.doc().unwrap().wb.clone();
        assert!(dest.execute("data.getData", import.clone()).unwrap_err().to_string().contains("already exists"));
        assert!(*dest.doc().unwrap().wb == *before);
        dest.execute("data.modelRemove", json!({"name": "Sales"})).unwrap();
        dest.execute("data.getData", import).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_query_whose_sheet_was_deleted_does_not_write_to_its_successor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        std::fs::write(&path, "Region,Qty\nEast,3\n").unwrap();
        let mut dest = s();
        dest.execute("data.getData", json!({"path": path, "queryName": "Sales"})).unwrap();
        dest.execute("home.deleteSheet", json!({"sheet": "Sales"})).unwrap();
        dest.execute("home.insertSheet", json!({"name": "Sales"})).unwrap();
        dest.execute("range.setValues", json!({"range": "Sales!A1", "values": [["Region", "Qty"], ["East", 3]]})).unwrap();
        std::fs::write(&path, "Region,Qty\nEast,4\n").unwrap();
        let error = dest.execute("data.getData", json!({"path": path, "refreshQuery": "Sales"})).unwrap_err();
        assert!(error.to_string().contains("destination sheet is missing"), "{error}");
    }

    #[test]
    fn supplied_bytes_import_without_a_path() {
        use gridcraft_core::{CellRef, Value};
        let mut dest = s();
        let bytes = crate::io::base64_encode(b"Region,Qty\nEast,3\n");
        dest.execute("data.getData", json!({"bytes": bytes, "format": "csv"})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::parse("B2").unwrap()), Value::Number(3.0));
        // Bytes without a stated format are refused, not guessed.
        assert!(dest.execute("data.getData", json!({"bytes": bytes})).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_remote_query_saves_its_reference_and_refreshes_from_fresh_bytes() {
        use gridcraft_core::{CellRef, Value};
        let make = |qty: i64| {
            let mut src = s();
            src.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Qty"], ["East", qty]]})).unwrap();
            crate::io::base64_encode(&gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap())
        };
        let remote = json!({"site": "files.example.invalid", "drive": "b!abc", "item": "01ITEM", "label": "sales.xlsx"});
        let mut dest = s();
        dest.execute("data.getData", json!({"bytes": make(3), "format": "xlsx", "remote": remote, "queryName": "Sales", "sourceRange": "A1:B2"}))
            .unwrap();
        let listed = dest.execute("data.queries", json!({})).unwrap();
        assert_eq!(listed["queries"][0]["remote"]["item"], json!("01ITEM"));
        assert!(listed["queries"][0].get("path").is_none_or(serde_json::Value::is_null));
        // A different item is refused; fresh bytes for the same item refresh.
        let other = json!({"site": "files.example.invalid", "drive": "b!abc", "item": "02OTHER"});
        assert!(dest.execute("data.getData", json!({"bytes": make(9), "format": "xlsx", "remote": other, "refreshQuery": "Sales"})).is_err());
        dest.execute("data.getData", json!({"bytes": make(9), "format": "xlsx", "remote": remote, "refreshQuery": "Sales"})).unwrap();
        let sheet = dest.doc().unwrap().wb.sheet_index("Sales").and_then(|i| dest.doc().unwrap().wb.sheet(i)).unwrap();
        assert_eq!(sheet.value(CellRef::parse("B2").unwrap()), Value::Number(9.0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_saved_query_refuses_two_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.csv");
        std::fs::write(&path, "Region,Qty\nEast,1\n").unwrap();
        let bytes = crate::io::base64_encode(b"Region,Qty\nEast,3\n");
        let remote = json!({"site": "files.example.invalid", "drive": "b!abc", "item": "01ITEM"});
        let mut dest = s();
        // Each would load one source and refresh from the other.
        for params in [
            json!({"path": path, "bytes": bytes, "format": "csv", "queryName": "Sales"}),
            json!({"path": path, "remote": remote, "format": "csv", "queryName": "Sales"}),
            json!({"path": path, "bytes": bytes, "remote": remote, "format": "csv", "queryName": "Sales"}),
        ] {
            let error = dest.execute("data.getData", params.clone()).unwrap_err().to_string();
            assert!(error.contains("exactly one source"), "{params}: {error}");
        }
        assert_eq!(dest.execute("data.queries", json!({})).unwrap()["queries"], json!([]));
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), 1);
        dest.execute("data.getData", json!({"path": path, "queryName": "Sales"})).unwrap();
        let error = dest.execute("data.getData", json!({"path": path, "bytes": bytes, "format": "csv", "refreshQuery": "Sales"})).unwrap_err();
        assert!(error.to_string().contains("exactly one source"), "{error}");
        dest.execute("data.getData", json!({"path": path, "refreshQuery": "Sales"})).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn preview_and_transform_steps_apply_without_touching_the_document() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sales.xlsx");
        let mut src = s();
        src.execute(
            "range.setValues",
            json!({"range": "A1", "values": [["Region", "Qty", "Price"], ["East", 3, 3], ["West", 4, 8], ["North", 2, 5]]}),
        )
        .unwrap();
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        let steps = json!([
            {"op": "filter", "column": "Qty", "operator": ">", "value": "2"},
            {"op": "calculate", "name": "Gross", "left": "Qty", "operator": "*", "right": "Price"},
            {"op": "select", "columns": ["Region", "Gross"]}
        ]);
        let sheets = dest.doc().unwrap().wb.sheets.len();
        let preview = dest.execute("data.getData", json!({"path": path, "sourceRange": "A1:C4", "preview": true, "steps": steps})).unwrap();
        assert_eq!((preview["rows"].as_u64(), preview["cols"].as_u64()), (Some(3), Some(2)), "{preview}");
        assert_eq!(preview["values"][1][1], json!("9"));
        assert_eq!(preview["values"][2][1], json!("32"));
        assert_eq!(dest.doc().unwrap().wb.sheets.len(), sheets, "preview must not add sheets");
        // An unknown step is refused before anything is written.
        assert!(
            dest.execute("data.getData", json!({"path": path, "sourceRange": "A1:C4", "preview": true, "steps": [{"op": "dropTable"}]})).is_err()
        );
        // Loading with the same steps lands the transformed table on a new sheet.
        dest.execute("data.getData", json!({"path": path, "sourceRange": "A1:C4", "steps": steps})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::parse("B3").unwrap()), Value::Number(32.));
    }

    #[test]
    fn a_separator_is_one_character_the_reader_can_split_at() {
        let mut s = s();
        for bad in ["||", "", "\"", "€"] {
            assert!(s.execute("data.fromTextCsv", json!({"text": "a||b", "delimiter": bad})).is_err(), "{bad:?}");
        }
        // Up to U+00FF the reader splits at the character itself.
        let out = s.execute("data.fromTextCsv", json!({"text": "a§b\n1§2", "delimiter": "§"})).unwrap();
        assert_eq!(out["cols"].as_u64(), Some(2), "{out}");
    }

    #[test]
    fn sparse_imports_are_refused_before_their_rows_are_built() {
        let mut s = s();
        let sheets = s.doc().unwrap().wb.sheets.len();
        // 5,000 records with one field each: 5,001 × 5,000 slots once every record gets every field.
        let records: Vec<_> = (0..5_000).map(|i| json!({ format!("k{i}"): i })).collect();
        let text = serde_json::to_string(&records).unwrap();
        let err = s.execute("data.getData", json!({"text": text})).expect_err("too many cells");
        assert!(err.to_string().contains("too large"), "{err}");
        // A CSV whose last line reaches 16,001 columns, 1,000 lines down.
        let text = format!("1{}{}x", "\n".repeat(999), ",".repeat(16_000));
        let err = s.execute("data.fromTextCsv", json!({"text": text})).expect_err("too many cells");
        assert!(err.to_string().contains("too large"), "{err}");
        assert_eq!(s.doc().unwrap().wb.sheets.len(), sheets);
        // Small imports still work.
        let out = s.execute("data.getData", json!({"text": r#"[{"a": 1}, {"b": 2}]"#})).unwrap();
        assert_eq!((out["rows"].as_u64(), out["cols"].as_u64()), (Some(3), Some(2)), "{out}");
    }

    #[test]
    fn a_range_of_only_spill_children_has_saved_values() {
        use super::check_saved_values;
        use gridcraft_core::{CellRef, RangeRef, Value};
        use gridcraft_model::Workbook;
        let mut wb = Workbook::new();
        wb.sheet_mut(0).unwrap().spill.insert(CellRef::new(1, 0), Value::Number(2.0));
        let mut warnings = Vec::new();
        // Selecting only the spill child must not report "no saved values".
        check_saved_values(
            &wb,
            &super::Source { sheet: 0, range: RangeRef::new(CellRef::new(1, 0), CellRef::new(1, 0)), table_header: false },
            &mut warnings,
        )
        .unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_delimited_file_under_a_workbook_suffix_still_imports_as_text() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.xls");
        std::fs::write(&path, "Qty,Price\n3,4\n").unwrap();
        let mut dest = s();
        dest.execute("data.getData", json!({"path": path})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::parse("B2").unwrap()), Value::Number(4.0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn html_under_a_sylk_suffix_is_refused_for_replacement_but_opens_plainly() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.slk");
        std::fs::write(&path, "<html><table><tr><td>Qty</td><td>Price</td></tr><tr><td>3</td><td>4</td></tr></table></html>").unwrap();
        let mut dest = s();
        dest.execute("home.insertSheet", json!({"name": "Stock List"})).unwrap();
        dest.execute("range.setValues", json!({"range": "B2", "values": [[1, 2], [5, 6]]})).unwrap();
        let before = dest.doc().unwrap().wb.clone();
        let err = dest
            .execute("data.getData", json!({"path": path, "replaceRange": "'Stock List'!B2:C3"}))
            .expect_err("HTML is not a workbook to replace into");
        assert!(err.to_string().contains("Expected a workbook"), "{err}");
        assert_eq!(dest.doc().unwrap().wb, before, "the reserved block is untouched");
        // The same file imported plainly still takes the existing HTML fallback.
        dest.execute("data.getData", json!({"path": path})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::parse("B2").unwrap()), Value::Number(4.0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_genuine_sylk_file_still_imports_with_a_source_selection() {
        use gridcraft_core::{CellRef, Value};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.slk");
        std::fs::write(&path, "ID;PTEST;N;E\r\nC;Y1;X1;K3\r\nC;X2;K4\r\nE\r\n").unwrap();
        let mut dest = s();
        dest.execute("data.getData", json!({"path": path, "sourceRange": "A1:B1"})).unwrap();
        let sh = dest.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::parse("A1").unwrap()), Value::Number(3.0));
        assert_eq!(sh.value(CellRef::parse("B1").unwrap()), Value::Number(4.0));
    }

    #[test]
    fn write_parsed_copies_spill_values_as_plain_values() {
        use super::write_parsed;
        use gridcraft_core::{CellRef, RangeRef, Value};
        use gridcraft_model::{Cell, Formula, Workbook};
        // A source whose B2 holds only a spill from the B1 formula.
        let mut read = Workbook::new();
        {
            let sh = read.sheet_mut(0).unwrap();
            let mut anchor = Cell::formula(Formula::new("SEQUENCE(2)"));
            anchor.value = Value::Number(1.0);
            sh.cells.set(CellRef::new(0, 1), anchor);
            sh.spill.insert(CellRef::new(1, 1), Value::Number(2.0));
            sh.spill_ranges.insert(CellRef::new(0, 1), RangeRef::new(CellRef::new(0, 1), CellRef::new(1, 1)));
        }
        let mut dest = s();
        let range = write_parsed(&mut dest, 0, CellRef::new(0, 0), &read, 0, RangeRef::new(CellRef::new(0, 0), CellRef::new(1, 1))).unwrap();
        assert_eq!(range.a1(), "A1:B2");
        let sh = dest.doc().unwrap().wb.sheet(0).unwrap();
        assert_eq!(sh.value(CellRef::new(1, 1)), Value::Number(2.0));
        assert!(sh.cell(CellRef::new(0, 1)).unwrap().formula.is_none(), "imports stay values only");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn uncached_python_cell_warns_like_a_formula() {
        use gridcraft_core::{CellRef, Value};
        use gridcraft_model::{Cell, PyCode, StyleId};
        let mut src = s();
        {
            let wb = std::sync::Arc::make_mut(&mut src.doc_mut().unwrap().wb);
            let sh = wb.sheet_mut(0).unwrap();
            sh.set_cell(
                CellRef::parse("A1").unwrap(),
                Cell { value: Value::Empty, formula: None, style: StyleId::DEFAULT, py: Some(std::sync::Arc::new(PyCode::new("1"))) },
            );
            sh.set_cell(CellRef::parse("A2").unwrap(), Cell::value(Value::Number(7.0)));
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("py.xlsx");
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        let out = dest.execute("data.getData", json!({"path": path, "sourceRange": "A1:A2"})).unwrap();
        assert!(out["warnings"].as_array().into_iter().flatten().any(|w| w.as_str().is_some_and(|t| t.contains("Python"))), "{out}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_table_name_taken_by_a_defined_name_reports_a_partial_import() {
        use gridcraft_core::{CellRef, Value};
        use gridcraft_model::DefinedName;
        let mut src = s();
        src.execute("home.insertSheet", json!({"name": "Report"})).unwrap();
        src.execute("range.setValues", json!({"range": "A1", "values": [["Qty"], [42]]})).unwrap();
        src.execute("insert.table", json!({"range": "A1:A2", "name": "Items", "header": true})).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.xlsx");
        std::fs::write(&path, gridcraft_xlsx::write_xlsx(&src.doc().unwrap().wb).unwrap()).unwrap();
        let mut dest = s();
        // "Table1" is the name a new table would get; a defined name holds it.
        std::sync::Arc::make_mut(&mut dest.doc_mut().unwrap().wb).names_mut().push(DefinedName {
            name: "Table1".into(),
            scope: None,
            formula: "$A$1".into(),
            comment: String::new(),
            hidden: false,
        });
        let out = dest.execute("data.getData", json!({"path": path, "sourceTable": "Items", "sheet": "Inventory"})).unwrap();
        assert_eq!(out["table"], json!(false));
        assert!(out["warnings"].as_array().is_some_and(|w| !w.is_empty()), "{out}");
        let sh = dest.doc().unwrap().wb.sheet_index("Inventory").and_then(|i| dest.doc().unwrap().wb.sheet(i)).unwrap();
        assert_eq!(sh.value(CellRef::parse("A2").unwrap()), Value::Number(42.0));
        assert!(sh.tables.is_empty());
    }
}
