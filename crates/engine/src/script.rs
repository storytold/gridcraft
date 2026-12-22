//! The workbook side of the Office Scripts bridge: every call a script makes becomes a normal
//! engine command, so it is journaled, undoable and bounded exactly like the same action from the
//! ribbon. Errors come back as [`BridgeError`]s for the runtime to throw at the failing line.
//!
//! Getters go through the bridge-support queries (`script.rangeInfo`, `script.sheets`,
//! `script.selection`, `script.tables`, `script.charts`, `script.validation`, `script.workbook`,
//! `formulas.nameManager`, `cell.get`); setters and structural edits are the ordinary commands.
//! Address arithmetic (`getCell`, `getOffsetRange`, `getEntireRow`, …) is done on the parsed
//! range, because it is a fact about the address, not a workbook read.
//!
//! A member without a real counterpart is refused with a typed `notSupported` error naming the
//! class and member. `docs/office-scripts-coverage.md` lists every member and its status.

use serde_json::{Map, Value as Json, json};

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::ChartKind;
use gridcraft_script::BridgeError;

use crate::{Session, cmd};

/// Seconds a scripting call may take before the batch of formats/commands is too large.
const MAX_CELLS: u64 = 1_000_000;

/// A scalar fill may expand its text across the range; cap the expanded payload so one call
/// cannot make the host allocate gigabytes before the engine applies its per-cell text cap.
const MAX_FILL_BYTES: u64 = 8 * 1024 * 1024;

/// Runs one bridge call as a command on the active workbook.
// The dispatch is one large table: each arm is a thin adapter, which is clearer than a dozen
// helper traits for this interface.
#[allow(clippy::cognitive_complexity)]
pub(crate) fn execute_call(s: &mut Session, method: &str, params: &Json) -> Result<Json, BridgeError> {
    match method {
        // ---------------------------------------------------------------- Workbook
        "Workbook.getActiveWorksheet" => {
            let info = command(s, "script.sheets", json!({}))?;
            let name = info.get("active").and_then(Json::as_str).ok_or_else(|| BridgeError::engine("no active worksheet"))?;
            Ok(json!({"sheet": name}))
        }
        "Workbook.getWorksheets" => {
            let info = command(s, "script.sheets", json!({}))?;
            Ok(info.get("sheets").cloned().unwrap_or_else(|| Json::Array(Vec::new())))
        }
        "Workbook.getSelectedRange" => {
            let info = command(s, "script.selection", json!({}))?;
            Ok(json!({"sheet": info["sheet"], "address": info["address"]}))
        }
        "Workbook.getSelectedRangeAreas" | "Workbook.getSelectedRanges" => {
            let info = command(s, "script.selection", json!({}))?;
            Ok(json!({"sheet": info["sheet"], "address": info["address"], "areas": info["areas"]}))
        }
        "Workbook.getActiveCell" => {
            let info = command(s, "script.selection", json!({}))?;
            Ok(json!({"sheet": info["sheet"], "address": info["active"]}))
        }
        "Workbook.getName" => Ok(Json::String(command(s, "script.workbook", json!({}))?["name"].as_str().unwrap_or("").to_string())),
        "Workbook.getIsDirty" => Ok(command(s, "script.workbook", json!({}))?["dirty"].clone()),
        "Workbook.getApplication" => {
            let info = command(s, "script.workbook", json!({}))?;
            Ok(json!({"name": info["app"], "version": info["version"]}))
        }
        "Workbook.addWorksheet" => {
            let mut p = Map::new();
            if let Some(name) = params.get("name").and_then(Json::as_str) {
                p.insert("name".into(), Json::String(name.to_string()));
            }
            // ExcelScript appends (or inserts at `position`) without activating; the engine's
            // command inserts before an index and activates the new sheet, so pass the resolved
            // index and reactivate the original.
            let before = command(s, "script.sheets", json!({}))?;
            let active = before["active"].as_str().map(str::to_string);
            let count = before["sheets"].as_array().map_or(0, Vec::len) as u64;
            let position = match params.get("position") {
                None | Some(Json::Null) => count,
                Some(value) => value
                    .as_u64()
                    .filter(|p| *p <= count)
                    .ok_or_else(|| BridgeError::invalid_argument("addWorksheet position is outside the sheet list"))?,
            };
            p.insert("before".into(), json!(position));
            let result = command(s, "home.insertSheet", Json::Object(p))?;
            let name = result.get("name").cloned().unwrap_or(Json::Null);
            if let Some(active) = active {
                command(s, "sheet.activate", json!({"sheet": active}))?;
            }
            Ok(json!({"sheet": name}))
        }
        "Workbook.getNames" => command(s, "formulas.nameManager", json!({})),
        "Workbook.getNamedItem" => {
            let name = member_str(params, "name")?;
            let names = command(s, "formulas.nameManager", json!({}))?;
            Ok(names
                .as_array()
                .and_then(|a| a.iter().find(|n| n["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(&name))))
                .cloned()
                .unwrap_or(Json::Null))
        }

        // ---------------------------------------------------------------- NamedItem
        "NamedItem.getName" => Ok(Json::String(member_str(params, "name")?)),
        "NamedItem.getRefersTo"
        | "NamedItem.getFormula"
        | "NamedItem.getScope"
        | "NamedItem.getComment"
        | "NamedItem.getVisible"
        | "NamedItem.getType" => {
            let name = member_str(params, "name")?;
            let names = command(s, "formulas.nameManager", json!({}))?;
            let entry = names
                .as_array()
                .and_then(|a| a.iter().find(|n| n["name"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(&name))))
                .cloned()
                .ok_or_else(|| BridgeError::invalid_argument(format!("there is no name called `{name}`")))?;
            Ok(match method {
                "NamedItem.getRefersTo" | "NamedItem.getFormula" => entry["refersTo"].clone(),
                "NamedItem.getScope" => Json::String(if entry["scope"].as_str() == Some("Workbook") { "Workbook" } else { "Worksheet" }.into()),
                "NamedItem.getComment" => entry["comment"].clone(),
                "NamedItem.getVisible" => Json::Bool(true),
                _ => Json::String(named_type(&entry).into()),
            })
        }

        // ---------------------------------------------------------------- Worksheet
        "Worksheet.getRange" => {
            let (sheet, range) = checked_range(s, params)?;
            Ok(json!({"sheet": sheet, "address": range.a1()}))
        }
        "Range.getBoundingRect" | "Range.getRangeBetween" => {
            let first = parse_range(params)?;
            let text =
                params.get("otherRange").and_then(Json::as_str).ok_or_else(|| BridgeError::invalid_argument("this call needs `otherRange`"))?;
            let other = RangeRef::parse(text).ok_or_else(|| BridgeError::invalid_argument(format!("`{text}` is not a range")))?;
            let sheet = sheet_name(s, params)?;
            Ok(json!({"sheet": sheet, "address": first.union(&other).a1()}))
        }
        "Worksheet.getCell" => {
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            Ok(json!({"sheet": sheet, "address": cell.a1()}))
        }
        "Worksheet.getUsedRange" => {
            let sheet = sheet_name(s, params)?;
            let values_only = params.get("valuesOnly").and_then(Json::as_bool).unwrap_or(false);
            let used = if values_only {
                // Formatting-only cells do not count: bound the cells that hold a value/formula.
                let mut address = None;
                if let Ok(d) = s.doc()
                    && let Some(index) = d.wb.sheet_index(&sheet)
                    && let Some(sh) = d.wb.sheets.get(index)
                {
                    let mut bounds: Option<RangeRef> = None;
                    for (c, cell) in sh.cells.iter() {
                        if cell.value != gridcraft_core::Value::Empty || cell.formula.is_some() || cell.py.is_some() {
                            let one = RangeRef::new(c, c);
                            bounds = Some(bounds.map_or(one, |b| b.union(&one)));
                        }
                    }
                    address = bounds.map(|b| b.a1());
                }
                address
            } else {
                let sheets = command(s, "script.sheets", json!({}))?;
                sheets["sheets"]
                    .as_array()
                    .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(sheet.as_str())))
                    .and_then(|x| x["usedRange"].as_str())
                    .map(str::to_string)
            };
            Ok(json!({"sheet": sheet, "address": used}))
        }
        "Worksheet.getName" => Ok(Json::String(sheet_name(s, params)?)),
        "Worksheet.setName" => {
            let name = member_str(params, "name")?;
            let sheet = sheet_name(s, params)?;
            command(s, "sheet.rename", json!({"sheet": sheet, "name": name}))?;
            Ok(json!({"sheet": name}))
        }
        "Worksheet.activate" => {
            let sheet = sheet_name(s, params)?;
            command(s, "sheet.activate", json!({"sheet": sheet}))?;
            Ok(Json::Null)
        }
        "Worksheet.delete" => {
            let sheet = sheet_name(s, params)?;
            command(s, "home.deleteSheet", json!({"sheet": sheet}))?;
            Ok(Json::Null)
        }
        "Worksheet.getStandardHeight" | "Worksheet.getStandardWidth" => {
            let sheets = command(s, "script.sheets", json!({}))?;
            let sheet = sheet_name(s, params)?;
            let entry = sheets["sheets"]
                .as_array()
                .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(sheet.as_str())))
                .cloned()
                .unwrap_or(Json::Null);
            if method.ends_with("Height") {
                return Ok(entry["standardHeight"].clone());
            }
            // The model keeps the width in pixels; ExcelScript's `getStandardWidth` reports the
            // characters of the Column Width dialog (64 px → 8.43), like `range.columnWidth`.
            Ok(match entry["standardWidth"].as_f64() {
                Some(px) => Json::from(gridcraft_model::points_to_chars(px)),
                None => entry["standardWidth"].clone(),
            })
        }
        "Worksheet.getTables" => {
            let sheet = sheet_name(s, params)?;
            let tables = command(s, "script.tables", json!({"sheet": sheet}))?;
            Ok(Json::Array(tables.as_array().map(|a| a.iter().map(|t| json!({"name": t["name"]})).collect()).unwrap_or_default()))
        }
        "Worksheet.getCharts" => {
            let sheet = sheet_name(s, params)?;
            let charts = command(s, "script.charts", json!({"sheet": sheet}))?;
            Ok(Json::Array(charts.as_array().map(|a| a.iter().map(|c| json!({"id": c["id"], "name": c["name"]})).collect()).unwrap_or_default()))
        }
        "Worksheet.getIndex" => {
            let sheets = command(s, "script.sheets", json!({}))?;
            let sheet = sheet_name(s, params)?;
            Ok(sheets["sheets"]
                .as_array()
                .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(sheet.as_str())))
                .and_then(|x| x.get("index").cloned())
                .unwrap_or(Json::Null))
        }
        "Worksheet.getVisibility" => {
            let sheet = sheet_name(s, params)?;
            let visibility = s
                .doc()
                .ok()
                .and_then(|d| d.wb.sheet_index(&sheet).and_then(|index| d.wb.sheets.get(index)).map(|sh| sh.visibility))
                .unwrap_or_default();
            // Three states, as ExcelScript has: a VeryHidden sheet (an imported one) is not Hidden.
            Ok(Json::String(visibility_name(visibility).into()))
        }
        "Worksheet.setVisibility" => {
            let visibility = member_str(params, "visibility")?.to_ascii_lowercase();
            let sheet = sheet_name(s, params)?;
            // ExcelScript's `WorksheetVisibility` has these three members and nothing else: an
            // unknown name is refused instead of hiding the sheet it never named. The workbook
            // models VeryHidden (an imported sheet can be), but no command sets it, so a
            // VeryHidden request is refused instead of quietly saving an ordinary hidden sheet.
            match visibility.as_str() {
                "veryhidden" => return Err(BridgeError::not_supported("Worksheet.setVisibility(veryHidden)")),
                "visible" => command(s, "sheet.unhide", json!({"sheet": sheet}))?,
                "hidden" => command(s, "sheet.hide", json!({"sheet": sheet}))?,
                other => return Err(BridgeError::invalid_argument(format!("unknown visibility `{other}` (visible, hidden, veryHidden)"))),
            };
            Ok(Json::Null)
        }

        // ---------------------------------------------------------------- Range getters
        "Range.getValue" => {
            let info = range_info(s, params)?;
            Ok(cell_value(&info, "values"))
        }
        "Range.getValues" => {
            let info = range_info(s, params)?;
            Ok(text_or_empty(info.get("values").cloned().unwrap_or_else(|| Json::Array(Vec::new()))))
        }
        "Range.getText" => {
            let info = range_info(s, params)?;
            Ok(cell_value(&info, "texts"))
        }
        "Range.getTexts" => {
            let info = range_info(s, params)?;
            Ok(info.get("texts").cloned().unwrap_or_else(|| Json::Array(Vec::new())))
        }
        "Range.getFormula" => {
            let info = range_info(s, params)?;
            let formulas = formulas_with_values(&info);
            Ok(formulas
                .as_array()
                .and_then(|rows| rows.first())
                .and_then(|row| row.as_array())
                .and_then(|cells| cells.first())
                .cloned()
                .unwrap_or_else(|| Json::String(String::new())))
        }
        "Range.getFormulas" => {
            let info = range_info(s, params)?;
            // ExcelScript returns the value as text where the cell holds no formula.
            Ok(formulas_with_values(&info))
        }
        "Range.getNumberFormat" => {
            let info = range_info(s, params)?;
            Ok(cell_value(&info, "numberFormats"))
        }
        "Range.getNumberFormats" => {
            let info = range_info(s, params)?;
            Ok(info.get("numberFormats").cloned().unwrap_or_else(|| Json::Array(Vec::new())))
        }
        "Range.getAddress" | "Range.getAddressLocal" => Ok(Json::String(parse_range(params)?.a1())),
        "Range.getRowCount" => Ok(json!(parse_range(params)?.height())),
        "Range.getColumnCount" => Ok(json!(parse_range(params)?.width())),
        "Range.getRowIndex" => Ok(json!(parse_range(params)?.start.row)),
        "Range.getColumnIndex" => Ok(json!(parse_range(params)?.start.col)),
        "Range.getCell" => {
            let range = parse_range(params)?;
            let row = member_u32(params, "row")?;
            let col = member_u32(params, "column")?;
            let at = range.start.row.checked_add(row).zip(range.start.col.checked_add(col)).map(|(r, c)| CellRef::new(r, c));
            let Some(at) = at.filter(|c| c.row < gridcraft_core::MAX_ROWS && c.col < gridcraft_core::MAX_COLS) else {
                return Err(BridgeError::invalid_argument("getCell is outside the worksheet"));
            };
            let sheet = sheet_name(s, params)?;
            Ok(json!({"sheet": sheet, "address": at.a1()}))
        }
        "Range.getOffsetRange" => {
            let range = parse_range(params)?;
            let dr =
                params.get("rowOffset").and_then(Json::as_i64).ok_or_else(|| BridgeError::invalid_argument("getOffsetRange needs `rowOffset`"))?;
            let dc = params
                .get("columnOffset")
                .and_then(Json::as_i64)
                .ok_or_else(|| BridgeError::invalid_argument("getOffsetRange needs `columnOffset`"))?;
            let move_by = |v: u32, d: i64| -> Option<u32> {
                let n = i64::from(v).checked_add(d)?;
                if n < 0 { None } else { u32::try_from(n).ok() }
            };
            let (r0, c0) = (move_by(range.start.row, dr), move_by(range.start.col, dc));
            let (r1, c1) = (move_by(range.end.row, dr), move_by(range.end.col, dc));
            let (Some(r0), Some(c0), Some(r1), Some(c1)) = (r0, c0, r1, c1) else {
                return Err(BridgeError::invalid_argument("getOffsetRange is outside the worksheet"));
            };
            let moved = RangeRef::new(CellRef::new(r0, c0), CellRef::new(r1, c1));
            if moved.end.row >= gridcraft_core::MAX_ROWS || moved.end.col >= gridcraft_core::MAX_COLS {
                return Err(BridgeError::invalid_argument("getOffsetRange is outside the worksheet"));
            }
            let sheet = sheet_name(s, params)?;
            Ok(json!({"sheet": sheet, "address": moved.a1()}))
        }
        "Range.getEntireRow" => {
            let range = parse_range(params)?;
            let sheet = sheet_name(s, params)?;
            Ok(json!({"sheet": sheet, "address": RangeRef::rows(range.start.row, range.end.row).a1()}))
        }
        "Range.getEntireColumn" => {
            let range = parse_range(params)?;
            let sheet = sheet_name(s, params)?;
            Ok(json!({"sheet": sheet, "address": RangeRef::cols(range.start.col, range.end.col).a1()}))
        }
        "Range.getWorksheet" => Ok(json!({"sheet": sheet_name(s, params)?})),
        "Range.getTables" => {
            let range = parse_range(params)?;
            let sheet = sheet_name(s, params)?;
            let tables = command(s, "script.tables", json!({"sheet": sheet}))?;
            let mut out = Vec::new();
            for t in tables.as_array().into_iter().flatten() {
                if let Some(address) = t["range"].as_str()
                    && let Some(tr) = RangeRef::parse(address)
                    && tr.intersects(&range)
                {
                    out.push(json!({"name": t["name"]}));
                }
            }
            Ok(Json::Array(out))
        }
        "Range.getDataValidation" => {
            // The object exists even when the range has no rule yet: a script can call
            // `getDataValidation().setRule(...)` to create the first one. It carries the whole
            // range, so clear and the setters affect every cell the person selected.
            let range = parse_range(params)?;
            let sheet = sheet_name(s, params)?;
            Ok(json!({"sheet": sheet, "cell": range.start.a1(), "range": range.a1()}))
        }
        "Range.getComment" => {
            let (sheet, cell) = checked_cell(s, params, "range")?;
            let info = command(s, "cell.get", json!({"sheet": sheet, "cell": cell.a1()}))?;
            Ok(if info.get("comment").is_some_and(|c| !c.is_null()) { json!({"sheet": sheet, "cell": cell.a1()}) } else { Json::Null })
        }

        // ---------------------------------------------------------------- Range setters
        "Range.setValue" | "Range.setValues" | "Range.setFormula" | "Range.setFormulas" | "Range.setText" | "Range.setTexts" => {
            range_set(s, method, params)
        }
        "Range.setNumberFormat" => {
            let range = parse_range(params)?;
            let code = member_str(params, "format")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.numberFormat", json!({"sheet": sheet, "range": range.a1(), "code": code}))?;
            Ok(Json::Null)
        }
        "Range.setNumberFormats" => {
            let range = parse_range(params)?;
            let rows = params
                .get("formats")
                .and_then(Json::as_array)
                .ok_or_else(|| BridgeError::invalid_argument("setNumberFormats takes rows of formats"))?;
            if range.count() > MAX_CELLS {
                return Err(BridgeError::invalid_argument("setNumberFormats range is too large"));
            }
            // Validate the whole matrix before the first write: a bad entry must not leave the
            // earlier cells changed when the script catches the error.
            for row in rows {
                let Some(row) = row.as_array() else { return Err(BridgeError::invalid_argument("setNumberFormats takes rows of formats")) };
                if row.iter().any(|code| !code.is_string()) {
                    return Err(BridgeError::invalid_argument("a number format is text"));
                }
            }
            let sheet = sheet_name(s, params)?;
            for (ri, row) in rows.iter().enumerate() {
                let Some(row) = row.as_array() else { return Err(BridgeError::invalid_argument("setNumberFormats takes rows of formats")) };
                for (ci, code) in row.iter().enumerate() {
                    let Some(code) = code.as_str() else { return Err(BridgeError::invalid_argument("a number format is text")) };
                    let at = CellRef::new(
                        range.start.row.saturating_add(u32::try_from(ri).unwrap_or(u32::MAX)),
                        range.start.col.saturating_add(u32::try_from(ci).unwrap_or(u32::MAX)),
                    );
                    if at.row > range.end.row || at.col > range.end.col {
                        continue;
                    }
                    command(s, "home.numberFormat", json!({"sheet": sheet, "range": at.a1(), "code": code}))?;
                }
            }
            Ok(Json::Null)
        }
        "Range.insert" => {
            let range = parse_range(params)?;
            let shift = params.get("shift").and_then(Json::as_str).unwrap_or("down").to_ascii_lowercase();
            let sheet = sheet_name(s, params)?;
            command(s, "home.insertCells", json!({"sheet": sheet, "range": range.a1(), "shift": shift}))?;
            Ok(Json::Null)
        }
        "Range.delete" => {
            let range = parse_range(params)?;
            let shift = params.get("shift").and_then(Json::as_str).unwrap_or("up").to_ascii_lowercase();
            let sheet = sheet_name(s, params)?;
            command(s, "home.deleteCells", json!({"sheet": sheet, "range": range.a1(), "shift": shift}))?;
            Ok(Json::Null)
        }
        "Range.clear" => {
            let range = parse_range(params)?;
            // A clear is destructive: an `applyTo` that is not a string, or names a member this
            // bridge does not back (such as `resetContents`), is refused instead of reading as
            // `all` and clearing the formats too.
            let apply = match params.get("applyTo") {
                None | Some(Json::Null) => "all".to_string(),
                Some(Json::String(text)) => text.to_ascii_lowercase(),
                Some(_) => return Err(BridgeError::invalid_argument("clear applyTo must be a string (all, contents, formats)")),
            };
            let id = match apply.as_str() {
                "contents" => "edit.clearContents",
                "formats" => "edit.clearFormats",
                "all" => "edit.clearAll",
                other => return Err(BridgeError::invalid_argument(format!("unknown clear applyTo `{other}` (all, contents, formats)"))),
            };
            let sheet = sheet_name(s, params)?;
            command(s, id, json!({"sheet": sheet, "range": range.a1()}))?;
            Ok(Json::Null)
        }
        "Range.merge" => {
            let range = parse_range(params)?;
            let across = params.get("across").and_then(Json::as_bool).unwrap_or(false);
            let sheet = sheet_name(s, params)?;
            command(s, if across { "home.mergeAcross" } else { "home.mergeCells" }, json!({"sheet": sheet, "range": range.a1()}))?;
            Ok(Json::Null)
        }
        "Range.unmerge" => {
            let range = parse_range(params)?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.unmergeCells", json!({"sheet": sheet, "range": range.a1()}))?;
            Ok(Json::Null)
        }
        "Range.select" => {
            let range = parse_range(params)?;
            let sheet = sheet_name(s, params)?;
            command(s, "selection.set", json!({"sheet": sheet, "range": range.a1()}))?;
            Ok(Json::Null)
        }

        // ---------------------------------------------------------------- Format / Font / Fill / Borders
        "Range.getFormat" => Ok(json!({"kind": "format", "sheet": sheet_name(s, params)?, "range": parse_range(params)?.a1()})),
        "RangeFormat.getFont" => Ok(json!({"kind": "font", "sheet": sheet_name(s, params)?, "range": parse_range(params)?.a1()})),
        "RangeFormat.getFill" => Ok(json!({"kind": "fill", "sheet": sheet_name(s, params)?, "range": parse_range(params)?.a1()})),
        "RangeFormat.getBorders" => Ok(json!({"kind": "borders", "sheet": sheet_name(s, params)?, "range": parse_range(params)?.a1()})),
        "RangeFormat.getNumberFormat" => {
            let info = range_info(s, params)?;
            Ok(cell_value(&info, "numberFormats"))
        }
        "RangeFormat.setNumberFormat" => {
            let code = member_str(params, "format")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.numberFormat", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "code": code}))?;
            Ok(Json::Null)
        }
        "RangeFont.getBold"
        | "RangeFont.getItalic"
        | "RangeFont.getUnderline"
        | "RangeFont.getSize"
        | "RangeFont.getName"
        | "RangeFont.getColor"
        | "RangeFont.getStrikethrough"
        | "RangeFormat.getHorizontalAlignment"
        | "RangeFormat.getVerticalAlignment" => font_get(s, method, params),
        "RangeFont.setBold" => {
            let on = member_bool(params, "bold")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.bold", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "on": on}))?;
            Ok(Json::Null)
        }
        "RangeFont.setItalic" => {
            let on = member_bool(params, "italic")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.italic", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "on": on}))?;
            Ok(Json::Null)
        }
        "RangeFont.setUnderline" => {
            // ExcelScript spells the accounting styles `singleAccountant`/`doubleAccountant`
            // (`crates/script/data/excelscript-api.txt`), while `home.underline` takes
            // `singleAccounting`/`doubleAccounting` as its `style`. Both spellings land on the
            // model's own value, so a get→set round trip keeps an accounting underline instead of
            // falling back to a plain single or double one.
            let requested = member_str(params, "underline")?.to_ascii_lowercase();
            let style = match requested.as_str() {
                "none" => "none",
                "double" => "double",
                "singleaccountant" | "singleaccounting" => "singleAccounting",
                "doubleaccountant" | "doubleaccounting" => "doubleAccounting",
                _ => "single",
            };
            let sheet = sheet_name(s, params)?;
            command(s, "home.underline", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "style": style, "on": style != "none"}))?;
            Ok(Json::Null)
        }
        "RangeFont.setSize" => {
            let size = params.get("size").and_then(Json::as_f64).ok_or_else(|| BridgeError::invalid_argument("setSize needs a number"))?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.fontSize", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "size": size}))?;
            Ok(Json::Null)
        }
        "RangeFont.setName" => {
            let name = member_str(params, "name")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.fontName", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "name": name}))?;
            Ok(Json::Null)
        }
        "RangeFont.setColor" => {
            let color = member_str(params, "color")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.fontColor", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "color": color}))?;
            Ok(Json::Null)
        }
        "RangeFill.getColor" => {
            let info = range_info(s, params)?;
            Ok(style_field(&info, &["style", "fill", "color"]))
        }
        "RangeFill.setColor" => {
            let color = member_str(params, "color")?;
            let sheet = sheet_name(s, params)?;
            command(s, "home.fillColor", json!({"sheet": sheet, "range": parse_range(params)?.a1(), "color": color}))?;
            Ok(Json::Null)
        }
        "RangeFormat.getRangeBorder" => {
            let side = member_str(params, "side")?.to_ascii_lowercase();
            let sheet = sheet_name(s, params)?;
            Ok(json!({"kind": "border", "sheet": sheet, "range": parse_range(params)?.a1(), "side": side}))
        }
        "RangeBorder.getColor" | "RangeBorder.getStyle" | "RangeBorder.getWeight" | "RangeBorder.getSideIndex" => border_get(s, method, params),
        "RangeBorder.setColor" | "RangeBorder.setStyle" | "RangeBorder.setWeight" => {
            let color = params.get("color").and_then(Json::as_str);
            let style = params.get("style").and_then(Json::as_str);
            let weight = params.get("weight").and_then(Json::as_str);
            // ExcelScript `BorderIndex` values are `EdgeTop`-style; `border_edge` matches lowercase.
            let side = member_str(params, "side")?.to_ascii_lowercase();
            let edge = border_edge(side)?;
            let mut p = Map::new();
            p.insert("sheet".into(), Json::String(sheet_name(s, params)?));
            p.insert("range".into(), Json::String(parse_range(params)?.a1()));
            p.insert("edge".into(), Json::String(edge.clone()));
            if let Some(c) = color {
                p.insert("color".into(), Json::String(c.to_string()));
            }
            if style.is_some() || weight.is_some() {
                // The engine takes one style name for both halves, and the edge already carries
                // the other half: setStyle(Dash) then setWeight(Medium) is `mediumDashed`, not a
                // plain medium line. The getters report the halves from the same combined name,
                // read from the cells this edge writes (the bottom row for a bottom edge).
                let info = range_borders(s, params)?;
                let field = |key: &str| style_field(&info, &["borders", edge.as_str(), key]).as_str().map(str::to_string);
                let combined = match (style, weight) {
                    (Some(s), _) => border_style_for(&script_border_style(s), &field("weight").unwrap_or_else(|| "Thin".into())),
                    // A weight on a borderless edge starts the plain line at that weight, as
                    // Excel does; any other edge keeps its line style.
                    (None, Some(w)) => {
                        let pattern = script_border_style(&field("style").unwrap_or_else(|| "None".into()));
                        border_style_for(if pattern == "none" { "thin" } else { &pattern }, w)
                    }
                    (None, None) => String::new(),
                };
                p.insert("style".into(), Json::String(combined));
            }
            command(s, "home.drawBorder", Json::Object(p))?;
            Ok(Json::Null)
        }

        // ---------------------------------------------------------------- Table
        "Table.getRange" | "Table.getHeaderRowRange" | "Table.getDataBodyRange" | "Table.getTotalsRowRange" | "Table.getTotalRowRange" => {
            let table = table_info(s, params)?;
            let range = match method {
                "Table.getRange" => table["range"].clone(),
                "Table.getHeaderRowRange" => tables_row_range(&table, true),
                "Table.getTotalsRowRange" | "Table.getTotalRowRange" => tables_row_range(&table, false),
                _ => data_body_range(&table),
            };
            Ok(json!({"sheet": table["worksheet"], "address": range}))
        }
        "Table.getName" => Ok(table_info(s, params)?["name"].clone()),
        "Table.setName" => {
            let table = member_str(params, "table")?;
            let name = member_str(params, "name")?;
            command(s, "table.rename", json!({"table": table, "name": name}))?;
            Ok(json!({"table": name}))
        }
        "Table.getColumns" => {
            let table = table_info(s, params)?;
            Ok(Json::Array(
                table["columns"]
                    .as_array()
                    .map(|a| a.iter().map(|c| json!({"name": c["name"], "index": c["index"], "table": table["name"]})).collect())
                    .unwrap_or_default(),
            ))
        }
        "Table.getColumn" => {
            let table = table_info(s, params)?;
            // A numeric key is the zero-based column index; a string key matches ignoring case.
            let col = match params.get("name") {
                Some(Json::Number(index)) => {
                    table["columns"].as_array().and_then(|a| a.iter().find(|c| c["index"].as_u64() == index.as_u64())).cloned()
                }
                _ => {
                    let name = member_str(params, "name")?;
                    table["columns"]
                        .as_array()
                        .and_then(|a| a.iter().find(|c| c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&name))))
                        .cloned()
                }
            };
            Ok(col.map(|c| json!({"name": c["name"], "index": c["index"], "table": table["name"]})).unwrap_or(Json::Null))
        }
        "Table.getStyle" | "Table.getPredefinedTableStyle" => Ok(table_info(s, params)?["style"].clone()),
        "Table.setStyle" | "Table.setPredefinedTableStyle" => {
            let table = member_str(params, "table")?;
            let style = member_str(params, "style")?;
            command(s, "table.style", json!({"table": table, "style": style}))?;
            Ok(Json::Null)
        }
        "Table.getShowHeaders" | "Table.getShowTotals" => {
            let table = table_info(s, params)?;
            Ok(table[if method.ends_with("Headers") { "headerRow" } else { "totalsRow" }].clone())
        }
        "Table.setShowHeaders" | "Table.setShowTotals" => {
            let table = member_str(params, "table")?;
            let on = member_bool(params, "on")?;
            let id = if method.ends_with("Headers") { "table.headerRow" } else { "table.totalRow" };
            command(s, id, json!({"table": table, "on": on}))?;
            Ok(Json::Null)
        }
        "Table.convertToRange" => {
            let table = member_str(params, "table")?;
            command(s, "table.convertToRange", json!({"table": table}))?;
            Ok(Json::Null)
        }
        "Table.delete" => {
            let table = table_info(s, params)?;
            // Clearing a protected sheet can fail after the conversion; refuse before changing
            // anything so a caught error cannot leave the table object removed on its own.
            let protected = table["worksheet"]
                .as_str()
                .and_then(|name| s.doc().ok().and_then(|d| d.wb.sheet_index(name)))
                .and_then(|index| s.doc().ok().and_then(|d| d.wb.sheets.get(index)))
                .is_some_and(|sh| sh.is_protected());
            if protected {
                return Err(BridgeError::engine("Table.delete cannot clear a protected worksheet; unprotect it or delete the range instead"));
            }
            // Remove the table (and its filter) first, then clear its range: converting first also
            // drops the filter, so the clear reaches rows a filter was hiding, and it removes the
            // table look the conversion writes instead of leaving it on blank cells.
            command(s, "table.convertToRange", json!({"table": table["name"]}))?;
            command(s, "edit.clearAll", json!({"sheet": table["worksheet"], "range": table["range"]}))?;
            Ok(Json::Null)
        }
        "TableColumn.getRange"
        | "TableColumn.getHeaderRowRange"
        | "TableColumn.getDataBodyRange"
        | "TableColumn.getTotalsRowRange"
        | "TableColumn.getTotalRowRange"
        | "TableColumn.getRangeBetweenHeaderAndTotal" => {
            let (table, column) = table_column_info(s, params)?;
            let key = match method {
                "TableColumn.getRange" => "range",
                "TableColumn.getHeaderRowRange" => "headerRowRange",
                "TableColumn.getDataBodyRange" | "TableColumn.getRangeBetweenHeaderAndTotal" => "dataBodyRange",
                _ => "totalsRowRange",
            };
            Ok(json!({"sheet": table["worksheet"], "address": column[key]}))
        }
        "TableColumn.getName" => Ok(table_column_info(s, params)?.1["name"].clone()),
        "TableColumn.getIndex" => Ok(table_column_info(s, params)?.1["index"].clone()),

        // ---------------------------------------------------------------- Chart
        "Chart.getChartType" => Ok(chart_info(s, params)?["type"].clone()),
        "Chart.setChartType" => {
            let name = member_str(params, "type")?;
            let (kind, subtype) = chart_kind_from_name(&name);
            if !chart_name_known(&name) {
                return Err(BridgeError::not_supported(format!("Chart.setChartType({name})")));
            }
            let info = chart_info(s, params)?;
            let chart = info["id"].clone();
            command(s, "chart.changeType", json!({"sheet": info["worksheet"], "chart": chart, "type": kind, "subtype": subtype}))?;
            Ok(Json::Null)
        }
        "Chart.getRange" => Ok(chart_info(s, params)?["source"].clone()),
        "Chart.getName" => Ok(chart_info(s, params)?["name"].clone()),
        "Chart.setName" => {
            let info = chart_info(s, params)?;
            let chart = info["id"].clone();
            let name = member_str(params, "name")?;
            command(s, "chart.set", json!({"sheet": info["worksheet"], "chart": chart, "title": name}))?;
            Ok(Json::Null)
        }
        "Chart.getPosition" => {
            let info = chart_info(s, params)?;
            Ok(json!({"left": info["left"], "top": info["top"], "width": info["width"], "height": info["height"]}))
        }
        "Chart.setPosition" => {
            let info = chart_info(s, params)?;
            let sheet = info["worksheet"].as_str().ok_or_else(|| BridgeError::invalid_argument("the chart has no worksheet"))?;
            let (rows, cols) = chart_axes(s, sheet).ok_or_else(|| BridgeError::invalid_argument("the chart's worksheet is gone"))?;
            let mut p = Map::new();
            p.insert("sheet".into(), info["worksheet"].clone());
            p.insert("chart".into(), info["id"].clone());
            if let Some(start) = params.get("startCell").and_then(Json::as_str) {
                let start = CellRef::parse(start).ok_or_else(|| BridgeError::invalid_argument("setPosition takes a cell address"))?;
                let (x, y) = (cols.start(start.col), rows.start(start.row));
                p.insert("at".into(), Json::String(start.a1()));
                p.insert("dx".into(), json!(0.0));
                p.insert("dy".into(), json!(0.0));
                if let Some(end) = params.get("endCell").and_then(Json::as_str) {
                    let end = CellRef::parse(end).ok_or_else(|| BridgeError::invalid_argument("endCell is a cell address"))?;
                    // `endCell` is the bottom-right corner: the chart reaches the end of that cell.
                    p.insert("width".into(), json!(cols.start(end.col + 1) - x));
                    p.insert("height".into(), json!(rows.start(end.row + 1) - y));
                }
            } else {
                // Numeric positions are points from the sheet origin; translate them to the
                // anchor cell and its offsets.
                let left = params
                    .get("left")
                    .and_then(Json::as_f64)
                    .ok_or_else(|| BridgeError::invalid_argument("setPosition takes cells or a number position"))?;
                let top = params
                    .get("top")
                    .and_then(Json::as_f64)
                    .ok_or_else(|| BridgeError::invalid_argument("setPosition takes cells or a number position"))?;
                let (x, y) = (left * 4.0 / 3.0, top * 4.0 / 3.0);
                let (row, col) = (rows.at(y), cols.at(x));
                p.insert("at".into(), Json::String(CellRef::new(row, col).a1()));
                p.insert("dx".into(), json!(x - cols.start(col)));
                p.insert("dy".into(), json!(y - rows.start(row)));
                for key in ["width", "height"] {
                    if let Some(v) = params.get(key).and_then(Json::as_f64) {
                        p.insert(key.into(), json!(v * 4.0 / 3.0));
                    }
                }
            }
            command(s, "chart.set", Json::Object(p))?;
            Ok(Json::Null)
        }
        "Chart.getLeft" | "Chart.getTop" | "Chart.getWidth" | "Chart.getHeight" => {
            let info = chart_info(s, params)?;
            let key = match method {
                "Chart.getLeft" => "left",
                "Chart.getTop" => "top",
                "Chart.getWidth" => "width",
                _ => "height",
            };
            Ok(info[key].clone())
        }
        "Chart.setLeft" | "Chart.setTop" | "Chart.setWidth" | "Chart.setHeight" => {
            let info = chart_info(s, params)?;
            let value = params.get("value").and_then(Json::as_f64).ok_or_else(|| BridgeError::invalid_argument("this setter takes a number"))?;
            let px = value * 4.0 / 3.0;
            let sheet = info["worksheet"].as_str().ok_or_else(|| BridgeError::invalid_argument("the chart has no worksheet"))?;
            let mut p = json!({"sheet": info["worksheet"], "chart": info["id"]});
            match method {
                "Chart.setLeft" | "Chart.setTop" => {
                    let anchor =
                        info["anchor"].as_str().and_then(CellRef::parse).ok_or_else(|| BridgeError::invalid_argument("the chart has no anchor"))?;
                    let (rows, cols) = chart_axes(s, sheet).ok_or_else(|| BridgeError::invalid_argument("the chart's worksheet is gone"))?;
                    p["at"] = Json::String(anchor.a1());
                    // Keep the anchor cell at (or before) the requested position: the writer
                    // clamps a negative offset but keeps the old cell, which would move the chart.
                    if method == "Chart.setLeft" {
                        let col = cols.at(px);
                        p["at"] = Json::String(CellRef::new(anchor.row, col).a1());
                        p["dx"] = json!(px - cols.start(col));
                    } else {
                        let row = rows.at(px);
                        p["at"] = Json::String(CellRef::new(row, anchor.col).a1());
                        p["dy"] = json!(px - rows.start(row));
                    }
                }
                "Chart.setWidth" => p["width"] = json!(px),
                _ => p["height"] = json!(px),
            }
            command(s, "chart.set", p)?;
            Ok(Json::Null)
        }
        "Chart.delete" => {
            let info = chart_info(s, params)?;
            command(s, "chart.delete", json!({"sheet": info["worksheet"], "chart": info["id"]}))?;
            Ok(Json::Null)
        }

        // ---------------------------------------------------------------- Comment
        "Comment.getContent" | "Comment.getAuthorName" | "Comment.getVisible" => comment_get(s, method, params),
        "Comment.setContent" => {
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            let text = member_str(params, "text")?;
            command(s, "review.newComment", json!({"sheet": sheet, "cell": cell.a1(), "text": text}))?;
            Ok(Json::Null)
        }
        "Comment.delete" => {
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            command(s, "review.deleteComment", json!({"sheet": sheet, "cell": cell.a1()}))?;
            Ok(Json::Null)
        }

        // ---------------------------------------------------------------- DataValidation
        "DataValidation.getRule"
        | "DataValidation.getType"
        | "DataValidation.getErrorAlert"
        | "DataValidation.getPrompt"
        | "DataValidation.getIgnoreBlanks" => {
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            let rule = command(s, "script.validation", json!({"sheet": sheet, "cell": cell.a1()}))?;
            if rule.is_null() {
                return Ok(Json::Null);
            }
            Ok(match method {
                "DataValidation.getRule" => public_rule(&rule),
                "DataValidation.getType" => rule["type"].clone(),
                "DataValidation.getIgnoreBlanks" => rule["allowBlank"].clone(),
                "DataValidation.getErrorAlert" => json!({
                    "message": rule["errorMessage"],
                    "showAlert": rule["showError"],
                    "style": rule["errorStyle"],
                    "title": rule["errorTitle"],
                }),
                "DataValidation.getPrompt" => json!({
                    "message": rule["inputMessage"],
                    "showPrompt": rule["showInput"],
                    "title": rule["inputTitle"],
                }),
                _ => json!({
                    "type": rule["type"],
                    "operator": rule["operator"],
                    "formula1": rule["formula1"],
                    "formula2": rule["formula2"],
                    "allowBlank": rule["allowBlank"],
                    "errorStyle": rule["errorStyle"],
                    "errorMessage": rule["errorMessage"],
                }),
            })
        }
        "DataValidation.setErrorAlert" => {
            let alert = params.get("alert").and_then(Json::as_object).cloned().unwrap_or_default();
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            let range = validation_range(params, cell);
            let mut p = validation_rule(s, sheet, cell, &range)?;
            for (from, to) in [("message", "errorMessage"), ("title", "errorTitle"), ("showAlert", "showError")] {
                if let Some(v) = alert.get(from) {
                    p.insert(to.into(), v.clone());
                }
            }
            // `getErrorAlert` reports `Stop`; `data.validation` takes `stop`.
            if let Some(style) = alert.get("style").and_then(Json::as_str) {
                p.insert("errorStyle".into(), Json::String(style.to_ascii_lowercase()));
            }
            command(s, "data.validation", Json::Object(p))?;
            Ok(Json::Null)
        }
        "DataValidation.setPrompt" => {
            let prompt = params.get("prompt").and_then(Json::as_object).cloned().unwrap_or_default();
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            let range = validation_range(params, cell);
            let mut p = validation_rule(s, sheet, cell, &range)?;
            // The same names `getPrompt` reports back, `showPrompt` on `showInput`: a prompt set
            // to hidden must stay hidden through the rewrite.
            for (from, to) in [("message", "inputMessage"), ("title", "inputTitle"), ("showPrompt", "showInput")] {
                if let Some(v) = prompt.get(from) {
                    p.insert(to.into(), v.clone());
                }
            }
            command(s, "data.validation", Json::Object(p))?;
            Ok(Json::Null)
        }
        "DataValidation.setIgnoreBlanks" => {
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            let range = validation_range(params, cell);
            let mut p = validation_rule(s, sheet, cell, &range)?;
            // `data.validation` takes `ignoreBlank`; `allowBlank` here changed nothing.
            p.insert("ignoreBlank".into(), params.get("ignoreBlanks").cloned().unwrap_or(Json::Bool(true)));
            command(s, "data.validation", Json::Object(p))?;
            Ok(Json::Null)
        }
        "DataValidation.setRule" => validation_set(s, params),
        "DataValidation.delete" | "DataValidation.clear" => {
            let (sheet, cell) = checked_cell(s, params, "cell")?;
            let range = validation_range(params, cell);
            command(s, "data.validation", json!({"sheet": sheet, "range": range, "clear": true}))?;
            Ok(Json::Null)
        }

        // ---------------------------------------------------------------- RangeAreas
        "RangeAreas.getAreas" => {
            let areas = member_array(params, "areas")?;
            let sheet = sheet_name(s, params)?;
            Ok(Json::Array(areas.iter().map(|a| json!({"sheet": sheet, "address": a})).collect()))
        }
        "RangeAreas.getAddress" => Ok(Json::String(member_array(params, "areas")?.join(","))),

        // ---------------------------------------------------------------- console
        "console.log" => Ok(Json::Null),
        other => Err(BridgeError::not_supported(other)),
    }
}

fn command(s: &mut Session, id: &str, params: Json) -> Result<Json, BridgeError> {
    s.execute(id, params).map_err(|e| BridgeError::engine(e.to_string()))
}

fn member_str(params: &Json, key: &str) -> Result<String, BridgeError> {
    params.get(key).and_then(Json::as_str).map(str::to_string).ok_or_else(|| BridgeError::invalid_argument(format!("missing `{key}`")))
}

fn member_bool(params: &Json, key: &str) -> Result<bool, BridgeError> {
    params.get(key).and_then(Json::as_bool).ok_or_else(|| BridgeError::invalid_argument(format!("`{key}` must be true or false")))
}

fn member_u32(params: &Json, key: &str) -> Result<u32, BridgeError> {
    params
        .get(key)
        .and_then(Json::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| BridgeError::invalid_argument(format!("`{key}` must be a whole number from 0")))
}

fn member_array(params: &Json, key: &str) -> Result<Vec<String>, BridgeError> {
    let items = params.get(key).and_then(Json::as_array).ok_or_else(|| BridgeError::invalid_argument(format!("`{key}` must be a list")))?;
    items.iter().map(|v| v.as_str().map(str::to_string).ok_or_else(|| BridgeError::invalid_argument(format!("`{key}` holds text")))).collect()
}

/// The range in the call, parsed (the address is separate from the worksheet).
fn parse_range(params: &Json) -> Result<RangeRef, BridgeError> {
    let text = params.get("range").and_then(Json::as_str).ok_or_else(|| BridgeError::invalid_argument("this call needs a `range`"))?;
    RangeRef::parse(text).ok_or_else(|| BridgeError::invalid_argument(format!("`{text}` is not a range")))
}

/// The call's range checked against the workbook (the sheet exists, the address parses there).
fn checked_range(s: &mut Session, params: &Json) -> Result<(String, RangeRef), BridgeError> {
    let mut p = Map::new();
    if let Some(sheet) = params.get("sheet") {
        p.insert("sheet".into(), sheet.clone());
    }
    p.insert("range".into(), Json::String(parse_range(params)?.a1()));
    let range = cmd::target_range(s, &Json::Object(p)).map_err(|e| BridgeError::engine(e.to_string()))?;
    Ok((sheet_name(s, params)?, range))
}

fn checked_cell(s: &mut Session, params: &Json, key: &str) -> Result<(String, CellRef), BridgeError> {
    let sheet = sheet_name(s, params)?;
    let text = params.get(key).and_then(Json::as_str).ok_or_else(|| BridgeError::invalid_argument(format!("this call needs a `{key}`")))?;
    let cell = RangeRef::parse(text).map(|r| r.start).ok_or_else(|| BridgeError::invalid_argument(format!("`{text}` is not a cell")))?;
    let _ = s;
    Ok((sheet, cell))
}

/// The worksheet the call names, or the active one.
fn sheet_name(s: &mut Session, params: &Json) -> Result<String, BridgeError> {
    let mut p = Map::new();
    if let Some(sheet) = params.get("sheet") {
        p.insert("sheet".into(), sheet.clone());
    }
    let index = cmd::target_sheet(s, &Json::Object(p)).map_err(|e| BridgeError::engine(e.to_string()))?;
    let d = s.doc().map_err(|e| BridgeError::engine(e.to_string()))?;
    d.wb.sheet(index).map(|sh| sh.name.clone()).ok_or_else(|| BridgeError::engine("no such worksheet"))
}

fn range_info(s: &mut Session, params: &Json) -> Result<Json, BridgeError> {
    let mut p = Map::new();
    if let Some(sheet) = params.get("sheet") {
        p.insert("sheet".into(), sheet.clone());
    }
    p.insert("range".into(), Json::String(parse_range(params)?.a1()));
    command(s, "script.rangeInfo", Json::Object(p))
}

/// The border lines of the cells a range's edges write (`script.rangeBorders`), without the
/// range's values: a whole column is an ordinary border update (`home.borders` takes 2,000,000
/// cells), while `script.rangeInfo` stops at 1,000,000.
fn range_borders(s: &mut Session, params: &Json) -> Result<Json, BridgeError> {
    let mut p = Map::new();
    if let Some(sheet) = params.get("sheet") {
        p.insert("sheet".into(), sheet.clone());
    }
    p.insert("range".into(), Json::String(parse_range(params)?.a1()));
    command(s, "script.rangeBorders", Json::Object(p))
}

/// `Range.getFormulas`: formula text where a cell holds a formula, otherwise the value as text.
fn formulas_with_values(info: &Json) -> Json {
    let rows = info.get("formulas").and_then(Json::as_array).cloned().unwrap_or_default();
    let values = info.get("values").and_then(Json::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for (ri, row) in rows.into_iter().enumerate() {
        let value_row = values.get(ri).and_then(Json::as_array);
        let mut cells = Vec::new();
        match row {
            Json::Array(row) => {
                for (ci, cell) in row.into_iter().enumerate() {
                    if cell.is_null() {
                        cells.push(value_text(value_row.and_then(|r| r.get(ci)).cloned().unwrap_or(Json::Null)));
                    } else {
                        cells.push(text_or_empty(cell));
                    }
                }
            }
            other => cells.push(text_or_empty(other)),
        }
        out.push(Json::Array(cells));
    }
    Json::Array(out)
}

/// A cell value as the text `getFormulas` reports for a non-formula cell.
fn value_text(value: Json) -> Json {
    match value {
        Json::Null => Json::String(String::new()),
        Json::String(text) => Json::String(text),
        Json::Bool(true) => Json::String("TRUE".into()),
        Json::Bool(false) => Json::String("FALSE".into()),
        // `range_info` keeps an error as `{"error": "#N/A"}`; the formula matrix reports its text.
        Json::Object(map) => match map.get("error").and_then(Json::as_str) {
            Some(error) => Json::String(error.to_string()),
            None => Json::String(Json::Object(map).to_string()),
        },
        other => Json::String(other.to_string()),
    }
}

/// The top-left cell's value or text from a `script.rangeInfo` reply, empty cells as `""`
/// (ExcelScript never returns null for a cell).
fn cell_value(info: &Json, key: &str) -> Json {
    text_or_empty(info.get(key).and_then(|a| a.get(0)).and_then(|r| r.get(0)).cloned().unwrap_or(Json::Null))
}

fn text_or_empty(value: Json) -> Json {
    match value {
        Json::Null => Json::String(String::new()),
        Json::Array(rows) => Json::Array(rows.into_iter().map(text_or_empty).collect()),
        // An error cell is its error text to scripts (`#N/A`), never the internal object.
        Json::Object(map) => match map.get("error").and_then(Json::as_str) {
            Some(error) => Json::String(error.to_string()),
            None => Json::Object(map),
        },
        other => other,
    }
}

fn style_field(info: &Json, path: &[&str]) -> Json {
    let mut v = info;
    for key in path {
        v = match v.get(*key) {
            Some(next) => next,
            None => return Json::Null,
        };
    }
    v.clone()
}

fn font_get(s: &mut Session, method: &str, params: &Json) -> Result<Json, BridgeError> {
    // A scalar format getter reads one cell's style; it must not build a whole-column matrix.
    let mut single = params.clone();
    single["range"] = Json::String(parse_range(params)?.start.a1());
    let info = range_info(s, &single)?;
    let key = match method {
        "RangeFont.getBold" => &["style", "font", "bold"][..],
        "RangeFont.getItalic" => &["style", "font", "italic"][..],
        "RangeFont.getUnderline" => &["style", "font", "underline"][..],
        "RangeFont.getSize" => &["style", "font", "size"][..],
        "RangeFont.getName" => &["style", "font", "name"][..],
        "RangeFont.getColor" => &["style", "font", "color"][..],
        "RangeFont.getStrikethrough" => &["style", "font", "strikethrough"][..],
        "RangeFormat.getHorizontalAlignment" => &["style", "horizontalAlignment"][..],
        _ => &["style", "verticalAlignment"][..],
    };
    Ok(style_field(&info, key))
}

/// The bridge's name for a sheet's visibility: three states, as ExcelScript has.
fn visibility_name(visibility: gridcraft_model::Visibility) -> &'static str {
    match visibility {
        gridcraft_model::Visibility::Visible => "visible",
        gridcraft_model::Visibility::Hidden => "hidden",
        gridcraft_model::Visibility::VeryHidden => "veryhidden",
    }
}

fn border_get(s: &mut Session, method: &str, params: &Json) -> Result<Json, BridgeError> {
    let info = range_borders(s, params)?;
    let side = member_str(params, "side")?.to_ascii_lowercase();
    let side = border_edge(side)?;
    let key = match method {
        "RangeBorder.getColor" => "color",
        "RangeBorder.getStyle" => "style",
        "RangeBorder.getWeight" => "weight",
        _ => "side",
    };
    if key == "side" {
        return Ok(Json::String(side));
    }
    Ok(style_field(&info, &["borders", side.as_str(), key]))
}

fn border_edge(side: String) -> Result<String, BridgeError> {
    Ok(match side.as_str() {
        "top" | "edgetop" => "top",
        "bottom" | "edgebottom" => "bottom",
        "left" | "edgeleft" => "left",
        "right" | "edgeright" => "right",
        "diagonaldown" => "diagonalDown",
        "diagonalup" => "diagonalUp",
        other => return Err(BridgeError::not_supported(format!("RangeBorder side `{other}`"))),
    }
    .to_string())
}

/// Maps the ExcelScript border line style names to the engine's.
fn script_border_style(style: &str) -> String {
    match style.to_ascii_lowercase().as_str() {
        "continuous" => "thin",
        "dash" => "dashed",
        "dot" => "dotted",
        "dashdot" => "dashDot",
        "dashdotdot" => "dashDotDot",
        "slantdashdot" => "slantDashDot",
        "double" => "double",
        "none" => "none",
        other => other,
    }
    .to_string()
}

/// The engine's one border style for the two halves the ExcelScript setters name. The model
/// stores Excel's own combined names — a medium dashed edge is `mediumDashed` — so the pair is
/// kept whenever Excel has a name for it; where it does not (a medium dotted line), the line
/// style stands, as in Excel's own flat style list, and a hairline is a line of its own.
fn border_style_for(style: &str, weight: &str) -> String {
    match (style, weight.to_ascii_lowercase().as_str()) {
        // `setStyle(None)` removes the line whatever weight it had, a hairline included: the
        // weight then only reports what the line would be.
        ("none", _) => "none".into(),
        (_, "hairline") => "hair".into(),
        ("thin", "medium") => "medium".into(),
        ("thin", "thick") => "thick".into(),
        ("thin", _) => "thin".into(),
        ("dashed", "medium") => "mediumDashed".into(),
        ("dashDot", "medium") => "mediumDashDot".into(),
        ("dashDotDot", "medium") => "mediumDashDotDot".into(),
        (style, _) => style.to_string(),
    }
}

fn range_set(s: &mut Session, method: &str, params: &Json) -> Result<Json, BridgeError> {
    let sheet = sheet_name(s, params)?;
    let range_ref = parse_range(params)?;
    let range = range_ref.a1();
    match method {
        "Range.setValue" | "Range.setValues" => {
            let key = if method == "Range.setValue" { "value" } else { "values" };
            let value = params.get(key).cloned().ok_or_else(|| BridgeError::invalid_argument(format!("missing `{key}`")))?;
            let mut values = if method == "Range.setValue" {
                // ExcelScript ignores a null scalar; an explicit clear is `Range.clear`.
                if value.is_null() {
                    return Ok(Json::Null);
                }
                if range_ref.count() > MAX_CELLS {
                    return Err(BridgeError::invalid_argument("setValue range is too large"));
                }
                if value.as_str().is_some_and(|text| (text.len() as u64).saturating_mul(range_ref.count()) > MAX_FILL_BYTES) {
                    return Err(BridgeError::invalid_argument("setValue text is too large for the range"));
                }
                let row = vec![value; range_ref.width() as usize];
                Json::Array(vec![Json::Array(row); range_ref.height() as usize])
            } else {
                value
            };
            if !values.is_array() {
                return Err(BridgeError::invalid_argument("setValues takes rows of values"));
            }
            if method == "Range.setValues" {
                // ExcelScript reads a string beginning with +, - or = as a formula; the engine's
                // unparsed write would otherwise store it as text.
                if let Some(rows) = values.as_array_mut() {
                    for row in rows {
                        if let Some(cells) = row.as_array_mut() {
                            for cell in cells {
                                if let Some(text) = cell.as_str()
                                    && (text.starts_with('+') || text.starts_with('-'))
                                {
                                    *cell = Json::String(format!("={text}"));
                                }
                            }
                        }
                    }
                }
                let rows = values.as_array().ok_or_else(|| BridgeError::invalid_argument("setValues takes rows of values"))?;
                if rows.len() != range_ref.height() as usize
                    || rows.iter().any(|row| row.as_array().is_none_or(|row| row.len() != range_ref.width() as usize))
                {
                    return Err(BridgeError::invalid_argument("setValues rows must match the range's height and width"));
                }
            }
            // The saved script carries stored values verbatim (`parse: false`): `record()`
            // substitutes what the cell stored, like a range write's values, because the shim
            // drops `parse`.
            let parse = params.get("parse").and_then(Json::as_bool).unwrap_or(false);
            let decode = params.get("decode").and_then(Json::as_bool).unwrap_or(false);
            command(s, "range.setValues", json!({"sheet": sheet, "range": range, "values": values, "parse": parse, "decode": decode}))?;
        }
        "Range.setFormula" | "Range.setFormulas" => {
            let key = if method == "Range.setFormula" { "formula" } else { "formulas" };
            let value = params.get(key).cloned().ok_or_else(|| BridgeError::invalid_argument(format!("missing `{key}`")))?;
            let values = if method == "Range.setFormula" {
                let text = value.as_str().ok_or_else(|| BridgeError::invalid_argument("setFormula takes text"))?;
                if range_ref.count() > MAX_CELLS {
                    return Err(BridgeError::invalid_argument("setFormula range is too large"));
                }
                if (text.len() as u64).saturating_mul(range_ref.count()) > MAX_FILL_BYTES {
                    return Err(BridgeError::invalid_argument("setFormula text is too large for the range"));
                }
                let row = vec![Json::String(formula(text)); range_ref.width() as usize];
                Json::Array(vec![Json::Array(row); range_ref.height() as usize])
            } else {
                let rows = value.as_array().ok_or_else(|| BridgeError::invalid_argument("setFormulas takes rows of formulas"))?;
                let mut out = Vec::new();
                for row in rows {
                    let row = row.as_array().ok_or_else(|| BridgeError::invalid_argument("setFormulas takes rows of formulas"))?;
                    out.push(Json::Array(
                        row.iter()
                            .map(|v| {
                                let text = v.as_str().ok_or_else(|| BridgeError::invalid_argument("a formula must be text"))?;
                                // A constant returned by `getFormulas` round-trips as that value,
                                // not as `=kept`; only text that starts with `=` is a formula.
                                Ok(Json::String(if text.starts_with('=') { formula(text) } else { text.to_string() }))
                            })
                            .collect::<Result<Vec<_>, _>>()?,
                    ));
                }
                Json::Array(out)
            };
            if values.as_array().is_none_or(|rows| {
                rows.len() != range_ref.height() as usize
                    || rows.iter().any(|row| row.as_array().is_none_or(|cells| cells.len() != range_ref.width() as usize))
            }) {
                return Err(BridgeError::invalid_argument("setFormulas matrix must match the range"));
            }
            let has_formula = values.as_array().is_some_and(|rows| {
                rows.iter().any(|row| row.as_array().is_some_and(|cells| cells.iter().any(|c| c.as_str().is_some_and(|t| t.starts_with('=')))))
            });
            let has_constant = values.as_array().is_some_and(|rows| {
                rows.iter().any(|row| row.as_array().is_some_and(|cells| cells.iter().any(|c| c.as_str().is_some_and(|t| !t.starts_with('=')))))
            });
            if has_formula && has_constant {
                // One flag covers the whole range, so a mixed matrix cannot be one write:
                // formulas need parsing, constants need verbatim (a literal leading apostrophe).
                // The group makes the per-cell writes one step: a refused cell rolls them all back.
                let mut written = 0usize;
                let result = s
                    .grouped("Set formulas", |s| -> crate::Result<()> {
                        for (r, row) in values.as_array().into_iter().flatten().enumerate() {
                            for (c, value) in row.as_array().into_iter().flatten().enumerate() {
                                let text = value.as_str().unwrap_or_default();
                                let cell = CellRef::new(range_ref.start.row + r as u32, range_ref.start.col + c as u32);
                                let mut p = json!({"sheet": sheet, "cell": cell.a1()});
                                if text.starts_with('=') {
                                    p["input"] = Json::String(formula(text));
                                } else {
                                    p["input"] = Json::String(text.to_string());
                                    p["verbatim"] = Json::Bool(true);
                                }
                                command(s, "cell.set", p).map_err(|e| crate::EngineError::Other(e.to_string()))?;
                                written += 1;
                            }
                        }
                        Ok(())
                    })
                    .map_err(|e| BridgeError::engine(e.to_string()));
                if result.is_err() {
                    // The group restored the workbook; remove the writes it made from the tail.
                    // Counting them (not an absolute pre-group length) survives a journal trim
                    // during the group.
                    let keep = s.journal.len().saturating_sub(written);
                    s.journal.truncate(keep);
                    s.sheet_names.truncate(keep);
                    s.write_values.truncate(keep);
                    s.cell_inputs.truncate(keep);
                    s.insert_positions.truncate(keep);
                    s.journal_docs.truncate(keep);
                }
                result?;
            } else {
                command(s, "range.setValues", json!({"sheet": sheet, "range": range, "values": values, "parse": false, "verbatim": has_constant}))?;
            }
        }
        _ => {
            // setText / setTexts: the text exactly as given. A leading apostrophe is text here,
            // never the marker that keeps formula-like text a text, so the write carries the
            // flag that keeps it verbatim.
            let key = if method == "Range.setText" { "text" } else { "texts" };
            let value = params.get(key).cloned().ok_or_else(|| BridgeError::invalid_argument(format!("missing `{key}`")))?;
            let values =
                if method == "Range.setText" { json!([[value.as_str().map_or(value.clone(), |s| Json::String(s.to_string()))]]) } else { value };
            if !values.is_array() {
                return Err(BridgeError::invalid_argument("setTexts takes rows of text"));
            }
            command(s, "range.setValues", json!({"sheet": sheet, "range": range, "values": values, "parse": false, "verbatim": true}))?;
        }
    }
    Ok(Json::Null)
}

/// ExcelScript's `DataValidationRule`: the criterion lives in the section named after its type.
fn public_rule(rule: &Json) -> Json {
    let key = match rule["type"].as_str().unwrap_or("None") {
        "WholeNumber" => "wholeNumber",
        "Decimal" => "decimal",
        "List" => "list",
        "Date" => "date",
        "Time" => "time",
        "TextLength" => "textLength",
        "Custom" => "custom",
        _ => "none",
    };
    let section = match key {
        "list" => json!({"source": rule["formula1"], "inCellDropDown": rule["inCellDropdown"]}),
        "custom" => json!({"formula": rule["formula1"]}),
        "none" => Json::Object(Map::new()),
        _ => json!({"operator": rule["operator"], "formula1": rule["formula1"], "formula2": rule["formula2"]}),
    };
    json!({
        key: section,
        "errorAlert": {
            "message": rule["errorMessage"],
            "showAlert": rule["showError"],
            "style": rule["errorStyle"],
            "title": rule["errorTitle"],
        },
        "prompt": {
            "message": rule["inputMessage"],
            "showPrompt": rule["showInput"],
            "title": rule["inputTitle"],
        },
        "ignoreBlanks": rule["allowBlank"],
    })
}

/// ExcelScript's `NamedItemType` for a name: a range reference, or the type of its value.
fn named_type(entry: &Json) -> &'static str {
    let refers = entry["refersTo"].as_str().unwrap_or_default().trim_start_matches('=');
    let (qualifier, local) = refers.rsplit_once('!').map_or(("", refers), |(q, l)| (q, l));
    let quoted = qualifier.starts_with('\'') && qualifier.ends_with('\'') && qualifier.len() > 1;
    let qualifier_is_sheet = quoted || !qualifier.chars().any(|c| "+-*/(){},&|<>=".contains(c));
    if qualifier_is_sheet && RangeRef::parse(local).is_some() {
        return "Range";
    }
    match &entry["value"] {
        Json::String(_) => "String",
        Json::Bool(_) => "Boolean",
        Json::Number(n) => {
            if n.as_f64().is_some_and(|v| v.fract() == 0.0 && v >= i32::MIN as f64 && v <= i32::MAX as f64) {
                "Integer"
            } else {
                "Double"
            }
        }
        Json::Array(_) => "Array",
        Json::Null => "Range",
        _ => "Error",
    }
}

fn formula(text: &str) -> String {
    if text.starts_with('=') { text.to_string() } else { format!("={text}") }
}

fn table_info(s: &mut Session, params: &Json) -> Result<Json, BridgeError> {
    let name = member_str(params, "table")?;
    // A script's table collection is workbook-wide: a table the shim returned may live on another
    // worksheet, so look on every one instead of only the active sheet.
    for sheet in sheet_names(s)? {
        let tables = command(s, "script.tables", json!({"sheet": sheet}))?;
        let found = tables.as_array().and_then(|a| a.iter().find(|t| t["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&name))));
        if let Some(table) = found {
            return Ok(table.clone());
        }
    }
    Err(BridgeError::invalid_argument(format!("there is no table called `{name}`")))
}

/// Every worksheet's name, in workbook order.
fn sheet_names(s: &mut Session) -> Result<Vec<String>, BridgeError> {
    let sheets = command(s, "script.sheets", json!({}))?;
    Ok(sheets["sheets"].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect()).unwrap_or_default())
}

fn table_column_info(s: &mut Session, params: &Json) -> Result<(Json, Json), BridgeError> {
    let table = table_info(s, params)?;
    let name = member_str(params, "column")?;
    let column = table["columns"]
        .as_array()
        .and_then(|a| a.iter().find(|c| c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&name))))
        .cloned()
        .ok_or_else(|| BridgeError::invalid_argument(format!("the table has no column called `{name}`")))?;
    Ok((table, column))
}

fn tables_row_range(table: &Json, header: bool) -> Json {
    let key = if header { "headerRow" } else { "totalsRow" };
    if table[key].as_bool() != Some(true) {
        return Json::Null;
    }
    let Some(range) = table["range"].as_str().and_then(RangeRef::parse) else { return Json::Null };
    let row = if header { range.start.row } else { range.end.row };
    // The table's own columns: a whole worksheet row would clear or read everything beside it.
    Json::String(RangeRef::new(gridcraft_core::CellRef::new(row, range.start.col), gridcraft_core::CellRef::new(row, range.end.col)).a1())
}

fn data_body_range(table: &Json) -> Json {
    let Some(range) = table["range"].as_str().and_then(RangeRef::parse) else { return Json::Null };
    let start = range.start.row.saturating_add(u32::from(table["headerRow"].as_bool() == Some(true)));
    let end = range.end.row.saturating_sub(u32::from(table["totalsRow"].as_bool() == Some(true)));
    if start > end {
        return Json::Null;
    }
    Json::String(RangeRef::new(gridcraft_core::CellRef::new(start, range.start.col), gridcraft_core::CellRef::new(end, range.end.col)).a1())
}

/// ExcelScript `DataValidationType` → the engine's type name.
fn validation_type(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "wholenumber" => "whole".into(),
        "none" => "any".into(),
        "textlength" => "textLength".into(),
        "custom" => "custom".into(),
        "date" => "date".into(),
        "time" => "time".into(),
        "decimal" => "decimal".into(),
        "list" => "list".into(),
        other => other.to_string(),
    }
}

/// ExcelScript `DataValidationOperator` → the engine's operator name.
fn validation_operator(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "equalto" => "equal".into(),
        "notequalto" => "notEqual".into(),
        "greaterthan" => "greater".into(),
        "lessthan" => "less".into(),
        "greaterthanorequalto" => "greaterOrEqual".into(),
        "lessthanorequalto" => "lessOrEqual".into(),
        "notbetween" => "notBetween".into(),
        "between" => "between".into(),
        other => other.to_string(),
    }
}

/// Whether the name is a ChartType the engine knows (so an invented one is refused).
fn chart_name_known(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "columnclustered"
            | "columnstacked"
            | "columnstacked100"
            | "barclustered"
            | "barstacked"
            | "barstacked100"
            | "line"
            | "linemarkers"
            | "linestacked"
            | "linemarkersstacked"
            | "linestacked100"
            | "linemarkersstacked100"
            | "linestacked100markers"
            | "linemarkersstacked100markers"
            | "pie"
            | "pieexploded"
            | "pieofpie"
            | "barofpie"
            | "doughnut"
            | "area"
            | "areastacked"
            | "areastacked100"
            | "scatter"
            | "scatterlines"
            | "bubble"
            | "bubble3deffect"
            | "radar"
            | "histogram"
            | "pareto"
            | "waterfall"
            | "funnel"
            | "treemap"
            | "sunburst"
            | "boxwhisker"
            | "stock"
    )
}

/// The row and column position indexes of a chart's worksheet, for sheet-origin geometry.
fn chart_axes(s: &Session, sheet: &str) -> Option<(gridcraft_model::LineIndex, gridcraft_model::LineIndex)> {
    let d = s.doc().ok()?;
    let index = d.wb.sheet_index(sheet)?;
    let sh = d.wb.sheets.get(index)?;
    Some((
        gridcraft_model::LineIndex::new(&sh.rows, sh.default_row_height, gridcraft_core::MAX_ROWS),
        gridcraft_model::LineIndex::new(&sh.cols, sh.default_col_width, gridcraft_core::MAX_COLS),
    ))
}

fn chart_info(s: &mut Session, params: &Json) -> Result<Json, BridgeError> {
    let id = member_u32(params, "id")?;
    // As with tables: the chart a script holds may be on any worksheet.
    for sheet in sheet_names(s)? {
        let charts = command(s, "script.charts", json!({"sheet": sheet}))?;
        let found = charts.as_array().and_then(|a| a.iter().find(|c| c["id"].as_u64() == Some(u64::from(id))));
        if let Some(chart) = found {
            return Ok(chart.clone());
        }
    }
    Err(BridgeError::invalid_argument(format!("there is no chart with id {id}")))
}

fn comment_get(s: &mut Session, method: &str, params: &Json) -> Result<Json, BridgeError> {
    let (sheet, cell) = checked_cell(s, params, "cell")?;
    let info = command(s, "cell.get", json!({"sheet": sheet, "cell": cell.a1()}))?;
    let comment = info.get("comment").cloned().unwrap_or(Json::Null);
    if comment.is_null() {
        return Err(BridgeError::invalid_argument("there is no comment on that cell"));
    }
    Ok(match method {
        "Comment.getContent" => comment.get("text").cloned().unwrap_or(Json::Null),
        "Comment.getAuthorName" => comment.get("author").cloned().unwrap_or(Json::Null),
        _ => Json::Bool(comment.get("visible").and_then(Json::as_bool).unwrap_or(false)),
    })
}

/// The current rule of a cell as `data.validation` parameters, for a setter that changes one part.
/// The whole range a `DataValidation` handle names, or its first cell when the shim sent only a cell.
fn validation_range(params: &Json, cell: CellRef) -> String {
    params.get("range").and_then(Json::as_str).map_or_else(|| cell.a1(), str::to_string)
}

fn validation_rule(s: &mut Session, sheet: String, cell: CellRef, range: &str) -> Result<Map<String, Json>, BridgeError> {
    let rule = command(s, "script.validation", json!({"sheet": sheet, "cell": cell.a1()}))?;
    // A setter copies the rule's criterion, written for the rule's top-left cell. Applying it to
    // part of the rule without rebasing would move the relative formula, so only the whole rule
    // may be updated through these setters.
    if let Some(existing) = rule.get("range").and_then(Json::as_str)
        && !existing.is_empty()
        && existing != range
    {
        return Err(BridgeError::invalid_argument("changing part of a validation rule would move its formula; select the whole rule"));
    }
    let mut p = Map::new();
    p.insert("sheet".into(), Json::String(sheet));
    p.insert("range".into(), Json::String(range.to_string()));
    if !p.contains_key("type") {
        // A setter on a blank validation handle creates an `Any` rule (prompt/alert without a
        // criterion); without a type `data.validation` would open the dialog instead.
        p.insert("type".into(), Json::String("any".into()));
    }
    if let Json::Object(fields) = rule {
        for key in [
            "type",
            "operator",
            "formula1",
            "formula2",
            "allowBlank",
            "errorStyle",
            "errorMessage",
            "errorTitle",
            "inputMessage",
            "inputTitle",
            "showError",
            "showInput",
            "inCellDropdown",
        ] {
            if let Some(v) = fields.get(key) {
                // `script.validation` names the rule as ExcelScript does (`allowBlank`,
                // `inCellDropdown`); `data.validation` takes `ignoreBlank` and `dropdown`.
                let (name, value) = match key {
                    "allowBlank" => ("ignoreBlank", v.clone()),
                    "inCellDropdown" => ("dropdown", v.clone()),
                    // `script.validation` reports ExcelScript's enum values (`WholeNumber`,
                    // `EqualTo`, `Stop`); `data.validation` takes the engine's (`whole`, `equal`,
                    // `stop`).
                    "type" => (key, v.as_str().map_or_else(|| v.clone(), |s| Json::String(validation_type(s)))),
                    "operator" => (key, v.as_str().map_or_else(|| v.clone(), |s| Json::String(validation_operator(s)))),
                    "errorStyle" => (key, v.as_str().map_or_else(|| v.clone(), |s| Json::String(s.to_ascii_lowercase()))),
                    _ => (key, v.clone()),
                };
                p.insert(name.into(), value);
            }
        }
    }
    Ok(p)
}

/// One engine parameter from a rule field: ExcelScript's enum values and the public field names
/// become the ones `data.validation` parses.
fn set_rule_param(p: &mut Map<String, Json>, key: &str, value: &Json) {
    let value = match key {
        "type" => value.as_str().map(|s| Json::String(validation_type(s))).unwrap_or_else(|| value.clone()),
        "operator" => value.as_str().map(|s| Json::String(validation_operator(s))).unwrap_or_else(|| value.clone()),
        // ExcelScript's `DataValidationAlertStyle` is `Stop`/`Warning`/`Information`.
        "errorStyle" => value.as_str().map(|s| Json::String(s.to_ascii_lowercase())).unwrap_or_else(|| value.clone()),
        // `formula1`/`formula2` are `string | number` in the public shape.
        "formula1" | "formula2" if value.is_number() => Json::String(value.to_string()),
        _ => value.clone(),
    };
    let key = match key {
        "allowBlank" | "ignoreBlanks" => "ignoreBlank",
        "inCellDropdown" | "inCellDropDown" => "dropdown",
        // `list.source` and `custom.formula` carry the criterion the engine calls `formula1`.
        "source" | "formula" => "formula1",
        "showAlert" => "showError",
        other => other,
    };
    p.insert(key.to_string(), value);
}

fn validation_set(s: &mut Session, params: &Json) -> Result<Json, BridgeError> {
    let (sheet, cell) = checked_cell(s, params, "cell")?;
    let rule = params.get("rule").and_then(Json::as_object).ok_or_else(|| BridgeError::invalid_argument("setRule takes a rule object"))?;
    let mut p = Map::new();
    p.insert("sheet".into(), Json::String(sheet));
    p.insert("range".into(), Json::String(validation_range(params, cell)));
    // The public rule can also name its type as a section: `{wholeNumber: {formula1, …}}`.
    // That shape carried no `type` before and opened the dialog instead of writing a rule.
    const PUBLIC_TYPES: [(&str, &str); 7] = [
        ("wholeNumber", "whole"),
        ("decimal", "decimal"),
        ("date", "date"),
        ("time", "time"),
        ("textLength", "textLength"),
        ("list", "list"),
        ("custom", "custom"),
    ];
    for (key, engine_type) in PUBLIC_TYPES {
        if let Some(section) = rule.get(key).and_then(Json::as_object) {
            p.insert("type".into(), Json::String(engine_type.to_string()));
            for (field, value) in section {
                set_rule_param(&mut p, field, value);
            }
        }
    }
    // The documented `DataValidationRule` is nested — `criteria` (`type`, `operator`,
    // `formula1`, `formula2`), `errorAlert`, `prompt` and `ignoreBlanks` — while the rule
    // `getRule` returns is flat. Both reach the same engine parameters, so either is accepted;
    // the nested sections win when both name the same field.
    let section = |key: &str| matches!(key, "criteria" | "errorAlert" | "prompt") || PUBLIC_TYPES.iter().any(|(name, _)| *name == key);
    for (key, value) in rule.iter().filter(|(key, _)| !section(key)) {
        set_rule_param(&mut p, key, value);
    }
    if let Some(criteria) = rule.get("criteria").and_then(Json::as_object) {
        for (key, value) in criteria {
            set_rule_param(&mut p, key, value);
        }
    }
    if let Some(alert) = rule.get("errorAlert").and_then(Json::as_object) {
        for (from, to) in [("message", "errorMessage"), ("title", "errorTitle"), ("style", "errorStyle"), ("showAlert", "showError")] {
            if let Some(value) = alert.get(from) {
                set_rule_param(&mut p, to, value);
            }
        }
    }
    if let Some(prompt) = rule.get("prompt").and_then(Json::as_object) {
        for (from, to) in [("message", "inputMessage"), ("title", "inputTitle"), ("showPrompt", "showInput")] {
            if let Some(value) = prompt.get(from) {
                set_rule_param(&mut p, to, value);
            }
        }
    }
    if !p.contains_key("type") {
        // Without a type `data.validation` opens the dialog and changes nothing, while the script
        // believes the rule was written.
        return Err(BridgeError::invalid_argument("setRule needs a validation type (wholeNumber, decimal, date, time, textLength, list, custom)"));
    }
    command(s, "data.validation", Json::Object(p))?;
    Ok(Json::Null)
}

/// The ExcelScript `ChartType` name for a model kind, as `ExcelScriptNs` defines it: the
/// getter must match the enum (`ColumnClustered`, `LineStacked`, `BoxWhisker`), or
/// `chart.getChartType() === ExcelScript.ChartType.pie` never holds. `chart_kind_from_name`
/// lowercases its input, so parsing still accepts either casing.
pub(crate) fn chart_type_name(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::ColumnClustered => "ColumnClustered",
        ChartKind::ColumnStacked => "ColumnStacked",
        ChartKind::ColumnStacked100 => "ColumnStacked100",
        ChartKind::BarClustered => "BarClustered",
        ChartKind::BarStacked => "BarStacked",
        ChartKind::BarStacked100 => "BarStacked100",
        ChartKind::Line => "Line",
        ChartKind::LineMarkers => "LineMarkers",
        ChartKind::LineStacked => "LineStacked",
        ChartKind::LineStacked100 => "LineStacked100",
        ChartKind::LineStacked100Markers => "LineMarkersStacked100",
        ChartKind::Pie => "Pie",
        ChartKind::Doughnut => "Doughnut",
        ChartKind::Area => "Area",
        ChartKind::AreaStacked => "AreaStacked",
        ChartKind::AreaStacked100 => "AreaStacked100",
        ChartKind::Scatter => "Scatter",
        ChartKind::ScatterLines => "ScatterLines",
        ChartKind::Bubble => "Bubble",
        ChartKind::Radar => "Radar",
        ChartKind::Histogram => "Histogram",
        ChartKind::Waterfall => "Waterfall",
        ChartKind::Funnel => "Funnel",
        ChartKind::Treemap => "Treemap",
        ChartKind::Sunburst => "Sunburst",
        ChartKind::BoxWhisker => "BoxWhisker",
        ChartKind::Stock => "Stock",
        ChartKind::Pareto => "Pareto",
        // ExcelScript has no combo chart type; the column form is the closest single kind.
        ChartKind::Combo => "ColumnClustered",
    }
}

/// The engine's `type`/`subtype` for an ExcelScript `ChartType` name.
fn chart_kind_from_name(name: &str) -> (&'static str, &'static str) {
    match name.to_ascii_lowercase().as_str() {
        "columnclustered" => ("column", ""),
        "columnstacked" => ("column", "stacked"),
        "columnstacked100" => ("column", "stacked100"),
        "barclustered" => ("bar", ""),
        "barstacked" => ("bar", "stacked"),
        "barstacked100" => ("bar", "stacked100"),
        "line" => ("line", ""),
        "linemarkers" => ("line", "markers"),
        "linestacked" | "linemarkersstacked" => ("line", "stacked"),
        "linestacked100" => ("line", "stacked100"),
        "linemarkersstacked100" => ("line", "stacked100Markers"),
        "linestacked100markers" | "linemarkersstacked100markers" => ("line", "stacked100Markers"),
        "pie" | "pieexploded" | "pieofpie" | "barofpie" => ("pie", ""),
        "doughnut" => ("doughnut", ""),
        "area" => ("area", ""),
        "areastacked" => ("area", "stacked"),
        "areastacked100" => ("area", "stacked100"),
        "scatter" => ("scatter", ""),
        "scatterlines" => ("scatter", "lines"),
        "bubble" | "bubble3deffect" => ("bubble", ""),
        "radar" => ("radar", ""),
        "histogram" => ("histogram", ""),
        "pareto" => ("pareto", ""),
        "waterfall" => ("waterfall", ""),
        "funnel" => ("funnel", ""),
        "treemap" => ("treemap", ""),
        "sunburst" => ("sunburst", ""),
        "boxwhisker" => ("boxWhisker", ""),
        "stock" => ("stock", ""),
        _ => ("column", ""),
    }
}

/// The bridge executor for one run: it holds the session the run may edit.
pub(crate) struct SessionBridge<'a> {
    pub session: &'a mut Session,
}

impl gridcraft_script::BridgeExecutor for SessionBridge<'_> {
    fn execute(&mut self, call: &gridcraft_script::BridgeCall) -> Result<Json, BridgeError> {
        execute_call(self.session, &call.method, &call.params)
    }
}

pub(crate) fn resolve_recorded_sheet_named(params: &Json, name: Option<&str>) -> Json {
    if params.get("sheet").and_then(Json::as_u64).is_none() {
        return params.clone();
    }
    let mut out = params.clone();
    if let Json::Object(map) = &mut out {
        match name {
            Some(name) => {
                map.insert("sheet".into(), Json::String(name.to_string()));
            }
            None => {
                map.remove("sheet");
            }
        }
    }
    out
}

/// `console.log` lines the runtime collected, capped to keep a runaway script from filling the
/// pane. The host caps bytes already; this caps the number of lines the result carries.
pub(crate) fn capped_output(mut output: Vec<String>) -> Vec<String> {
    const MAX_LINES: usize = 200;
    output.truncate(MAX_LINES);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_get_one_equals_sign() {
        assert_eq!(formula("SUM(A1:A2)"), "=SUM(A1:A2)");
        assert_eq!(formula("=SUM(A1:A2)"), "=SUM(A1:A2)");
    }

    #[test]
    fn a_very_hidden_sheet_has_its_own_visibility_name() {
        assert_eq!(visibility_name(gridcraft_model::Visibility::Visible), "visible");
        assert_eq!(visibility_name(gridcraft_model::Visibility::Hidden), "hidden");
        assert_eq!(visibility_name(gridcraft_model::Visibility::VeryHidden), "veryhidden");
    }

    #[test]
    fn table_row_ranges_follow_the_flags() {
        let table = json!({"range": "A1:C5", "headerRow": true, "totalsRow": true});
        assert_eq!(tables_row_range(&table, true), Json::String("A1:C1".into()));
        assert_eq!(tables_row_range(&table, false), Json::String("A5:C5".into()));
        assert_eq!(data_body_range(&table), Json::String("A2:C4".into()));
        let plain = json!({"range": "A1:C5", "headerRow": false, "totalsRow": false});
        assert_eq!(data_body_range(&plain), Json::String("A1:C5".into()));
    }

    #[test]
    fn the_stacked_line_names_map_to_the_stacked_line_kind() {
        // `lineStacked100` was once spelled with an uppercase `S` in a match on the lowercased
        // name, so the arm never matched and the chart became a clustered column without an error.
        for (name, expect) in [("lineStacked100", ("line", "stacked100")), ("lineMarkersStacked100", ("line", "stacked100Markers"))] {
            assert!(chart_name_known(name), "{name}");
            assert_eq!(chart_kind_from_name(name), expect, "{name}");
        }
        assert_eq!(chart_kind_from_name("lineStacked"), ("line", "stacked"));
    }

    #[test]
    fn chart_names_round_trip_for_the_core_kinds() {
        for kind in [ChartKind::ColumnClustered, ChartKind::LineMarkers, ChartKind::Pie, ChartKind::Doughnut, ChartKind::ScatterLines] {
            let name = chart_type_name(kind);
            let (t, sub) = chart_kind_from_name(name);
            assert_eq!(crate::cmd::insert::chart_kind(t, sub), kind, "{name}");
        }
    }

    #[test]
    fn chart_getter_names_match_the_excel_script_enum() {
        // `getChartType` must answer the `ExcelScriptNs` value (`ColumnClustered`), or a script
        // comparing with `ExcelScript.ChartType.pie` never matches. The parser lowercases, so
        // each returned name is still a known name the setter accepts back.
        for (kind, name) in
            [(ChartKind::ColumnClustered, "ColumnClustered"), (ChartKind::LineStacked, "LineStacked"), (ChartKind::BoxWhisker, "BoxWhisker")]
        {
            assert_eq!(chart_type_name(kind), name);
            assert!(chart_name_known(name), "{name}");
            let (t, sub) = chart_kind_from_name(name);
            assert_eq!(crate::cmd::insert::chart_kind(t, sub), kind, "{name}");
        }
        // ExcelScript has no combo type: the getter answers the closest kind, which parses back.
        assert_eq!(chart_type_name(ChartKind::Combo), "ColumnClustered");
        assert!(chart_name_known("ColumnClustered"));
    }
}
