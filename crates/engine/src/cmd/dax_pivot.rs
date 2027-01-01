//! Data-model PivotTables: `dataModel.createPivot` turns a model-backed
//! [`gridcraft_dax::pivot_table::PivotTable`] into a worksheet PivotTable whose cache is the
//! workbook data model, instead of a worksheet range.
//!
//! One call does the whole job:
//!
//! * renders the pivot against `Session::dax_model` (`PivotTable::render`), so the cells on the
//!   sheet are the same grid `dataModel.pivot` returns;
//! * converts the model and the pivot to [`gridcraft_xlsx::ModelPivotSpec`] — every table and
//!   column with its data type, the relationships, the measures with their DAX formula and number
//!   format, then the row/column fields, page filters, values, layout and totals;
//! * writes the report cells and builds `xl/pivotTables/pivotTableN.xml` with its
//!   `pivotCacheDefinition` through [`gridcraft_xlsx::attach_model_pivot`].
//!
//! # Where the pivot parts live
//!
//! [`gridcraft_xlsx::attach_model_pivot`] adds the pivot definitions to the workbook's kept
//! (pass-through) content — the cache definition, the PivotTable definition, `xl/connections.xml`,
//! the workbook's `<pivotCaches>` and the sheet's relationship — so the next save writes them and
//! the reply's `cached` is `true`. Excel can only refresh the cache when the package also carries
//! the model database (`xl/model/item.data`): the command passes it when the workbook already has
//! it, and a workbook without one opens with the report cells but a cache Excel cannot refresh.
//!
//! Filters are written as page fields: two rows per filter (the field caption and the selected
//! item) above the report body, which is what `pivotTableDefinition`'s `rowPageCount` describes.
//! The report grid itself starts below them.
//!
//! # Columns in the values area
//!
//! A `values` entry is a measure name, or `{column, aggregate}` — a model column summarized the
//! way Excel's implicit measures are. The command builds that implicit measure (`Sum of Amount`
//! over `SUM(Sales[Amount])`), appends it to the model for the duration of the call only, renders
//! and writes the pivot, then takes it out again: the Power Pivot window keeps exactly the
//! measures the user made. The measure is not lost from the workbook, because the pivot cache
//! needs it declared: it goes into the cache's measure list and into `xl/model/item.data`'s MDX
//! script, as any other measure does.
//!
//! # The field list
//!
//! `dataModel.pivotFields` is the read side of the same data: the model's tables, columns, measures
//! and relationships, every model PivotTable the workbook carries, and the settings of the one the
//! pane is showing. The PivotTables are not kept in the session — they live in the workbook's kept
//! pivot parts — and the command reads those parts in place
//! ([`gridcraft_xlsx::read_kept_model_pivots`]), so a field-list refresh never serializes the
//! workbook.

use std::collections::BTreeMap;
use std::sync::Arc;

use gridcraft_core::{CellRef, RangeRef, Value as CoreValue};
use gridcraft_dax::model::ModelColumn;
use gridcraft_dax::pivot_table::{PivotFilter, PivotLayout, PivotTable};
use gridcraft_dax::{DataModel, Measure, Scalar, parse_expression, pivot_fields};
use gridcraft_model::{Cell, NumFmt, Sheet, StyleId, Workbook};
use gridcraft_xlsx::{
    ModelPivotColumn, ModelPivotDataType, ModelPivotFieldRef, ModelPivotFilter, ModelPivotLayout, ModelPivotMeasure, ModelPivotPartInfo,
    ModelPivotRelationship, ModelPivotScalar, ModelPivotSpec, ModelPivotTable, ModelPivotValue,
};
use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, bad, cmd, edit};

/// The command that creates the PivotTable; also the id error messages name.
const CMD: &str = "dataModel.createPivot";
/// The field list query, and the id its parameter errors name.
const CMD_FIELDS: &str = "dataModel.pivotFields";

/// Most fields accepted on one axis, and most page filters.
const MAX_AXIS_FIELDS: usize = 64;
/// Most measures accepted in one values area.
const MAX_VALUE_FIELDS: usize = 64;
/// Most page filters in one PivotTable.
const MAX_FILTERS: usize = 32;
/// Most cells the written report may occupy (the render budget is separate).
const MAX_REPORT_CELLS: usize = 1_000_000;
/// The sheet part that carries a workbook data model, which a refreshable cache needs.
const MODEL_DATA_PART: &str = "xl/model/item.data";
/// Rows a page field takes above the report body: its caption and its selected item.
const PAGE_ROWS: usize = 2;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query
            "dataModel.pivotFields",
            "PivotTable Fields",
            ["Data", "Data Model"],
            None,
            "{name?} → {pivots: [{name, sheet, at}], model: {tables: [{name, columns: [{name, type}]}], measures: [{name, table, format}], relationships: [{from_table, from_column, to_table, to_column}]}, selected: {name, sheet, at, row_fields, column_fields, filters: [{field, allowed}], values, layout, row_subtotals, column_subtotals, grand_totals} | null} lists the data model's fields and the model PivotTables the workbook carries; `selected` is the named PivotTable's settings (null when `name` is absent or names no model PivotTable); `at` is the report body's top-left cell, below any page fields",
            has_model,
            field_list_cmd
        ),
        cmd!(
            "dataModel.createPivot",
            "Create PivotTable",
            ["Data", "Data Model"],
            None,
            "{measure?, values?: [measure | {column: \"Sales[Amount]\", aggregate?: Sum|Average|Count|Min|Max}, ..], row_fields?: [\"Sales[Region]\"], column_fields?: [..], filters?: [{field, allowed?: [value, ..], include_blank?} (an absent `allowed` is the page field's (All))], name?, sheet? (default: the active sheet), at? (default: A3), layout?: compact|outline|tabular, row_subtotals?, column_subtotals?, grand_totals?, replace?} writes a PivotTable backed by the data model: `measure` groups the rows (optional when `values` names a field; the first value then supplies its table), `values` (default `[measure]`) fills the values area with one measure column each — a measure name, or a column with the aggregation that summarizes it, which the command evaluates as Excel's implicit measure (`Sum of Amount`) without adding a measure to the model — and the reply's report cells plus the pivot cache and PivotTable definitions carry it; `replace` overwrites the report area — clearing the cells the previous report of `name` occupied — and re-applies that kept PivotTable → {name, sheet, at, rows, columns, values, cached}; `cached` says the workbook now carries the pivot parts, so a save keeps them (Excel still needs the model database part to refresh)",
            has_model,
            create_pivot
        ),
        cmd!(
            "insert.modelPivotTable",
            "PivotTable from Data Model",
            ["Insert", "Tables"],
            None,
            "{measure, values?, row_fields?, column_fields?, filters?, name?, sheet?, at?, layout?, row_subtotals?, column_subtotals?, grand_totals?, replace?} (same as dataModel.createPivot)",
            has_model,
            create_pivot
        ),
    ]
}

/// Both commands need a loaded model, exactly as the Power Pivot window does; the message is
/// `cmd/dax.rs`'s.
fn has_model(s: &Session) -> std::result::Result<(), String> {
    if s.dax_model.is_some() { Ok(()) } else { Err("no data model loaded".into()) }
}

fn other(msg: impl Into<String>) -> EngineError {
    EngineError::Other(msg.into())
}

// ---------------------------------------------------------------- command

fn create_pivot(s: &mut Session, p: &Json) -> Result<Json> {
    Ok(create(s, p, false)?.0)
}

/// [`create_pivot`] with the saved package the pivot parts live in.
///
/// The reply is the command's `{name, sheet, at, rows, columns, values, cached}`. The parts
/// themselves are attached to the workbook (`gridcraft_xlsx::attach_model_pivot`), so the next
/// save writes them; the package this returns is that save's bytes, for a caller that wants them
/// without saving to a file. The command drops them, which is why it asks for no package: building
/// one is a full zip of the workbook.
pub fn write_pivot(s: &mut Session, p: &Json) -> Result<(Json, Option<Vec<u8>>)> {
    create(s, p, true)
}

/// [`write_pivot`]'s and `create_pivot`'s body, as [the command's own
/// doc](self) describes it.
///
/// The values area may summarize columns the model never turned into measures. Those implicit
/// measures are appended to the model for the duration of the call — the renderer, the cache spec
/// and `xl/model/item.data` all read them there — and taken out before the reply, so a pivot over
/// a column leaves the Power Pivot window exactly as the user left it.
fn create(s: &mut Session, p: &Json, package: bool) -> Result<(Json, Option<Vec<u8>>)> {
    let area = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        // The measures earlier pivots declared live only in their kept cache definitions, so their
        // names and formulas are read from there: a second pivot may reuse a name only when it
        // means the same DAX formula, or it would rewrite the first pivot's measure in
        // `xl/model/item.data`. Only `{column, aggregate}` values make implicit measures, so a
        // measure-only values area skips the parse.
        let kept = if has_column_value(p) { kept_pivot_measures(s) } else { Vec::new() };
        values_area(model, p, &kept)?
    };
    let base = s.dax_model.as_ref().map_or(0, |model| model.measures.len());
    let generated: Vec<String> = area.implicit.iter().map(|measure| measure.name.clone()).collect();
    let inherited_generated = if p.get("replace").and_then(Json::as_bool).unwrap_or(false) {
        p.get("name").and_then(Json::as_str).map(|name| inherited_generated_definitions(s, name.trim())).unwrap_or_default()
    } else {
        Default::default()
    };
    if let Some(model) = s.dax_model.as_mut() {
        model.measures.extend(area.implicit);
    }
    let out = create_with(s, p, &area.names, base, &generated, &inherited_generated, package);
    if let Some(model) = s.dax_model.as_mut() {
        model.measures.truncate(base);
    }
    out
}

/// [`create`] with the implicit value measures already in the model.
fn create_with(
    s: &mut Session,
    p: &Json,
    value_fields: &[String],
    measure_count: usize,
    generated: &[String],
    inherited_generated: &BTreeMap<String, (String, String)>,
    package: bool,
) -> Result<(Json, Option<Vec<u8>>)> {
    if s.macro_debug.is_some() {
        return Err(other("finish or stop the macro debugger before creating a PivotTable"));
    }
    let replace = optional_bool(p, "replace")?.unwrap_or(false);
    let requested_name = optional_str(p, "name")?;
    let name = requested_name.map(str::trim).filter(|name| !name.is_empty());
    // Only a session measure can be replayed as `createPivot.measure`: a grouped-by-column report
    // stores its generated implicit measure's name, which must fall back to the current Values
    // entry (and its freshly generated implicit name) instead.
    let retained_source = if replace {
        name.and_then(|name| kept_pivot_source(s, name)).filter(|source| {
            s.dax_model.as_ref().is_some_and(|model| {
                model.measures.get(..measure_count).unwrap_or(&model.measures).iter().any(|measure| measure.name.eq_ignore_ascii_case(source))
            })
        })
    } else {
        None
    };
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    let pivot = pivot_param(model, p, value_fields, retained_source.as_deref())?;
    let table = pivot.render(model).map_err(|error| other(error.to_string()))?;
    let report = report_grid(&table)?;
    let values = spec_values(model, &pivot)?;
    let mut spec = spec_from_model(model, &pivot, &values)?;
    check_axes(&spec)?;
    let formats = value_formats(&values);
    let (sheet, at) = destination(s, p)?;
    let pages = page_rows_for(&spec);
    let model_data = model_data(s, measure_count, if replace { name } else { None })?;
    // Only a named PivotTable can be replaced: `attach_model_pivot` updates the part with that name
    // and otherwise adds one, so an unnamed `replace` would leave the old PivotTable attached and
    // stack a second one on the same cells.
    if replace && name.is_none() {
        return Err(other("`name` is required when `replace` is true."));
    }
    let body = CellRef::new(at.row.saturating_add((spec.filters.len() * PAGE_ROWS) as u32), at.col);
    let end = CellRef::new(
        body.row.saturating_add((report.len().saturating_sub(1)) as u32),
        body.col.saturating_add((report.first().map_or(0, Vec::len).saturating_sub(1)) as u32),
    );
    let area = RangeRef::new(at, end);
    let new_cells = ReportCells::new(at, pages.clone(), RangeRef::new(body, end));
    // A named `replace` re-applies the pivot the workbook keeps under that name: find what its
    // previous report occupied so the edit can clear it before writing a report of another shape.
    let previous = match (replace, name) {
        (true, Some(name)) => previous_report(s, name)?,
        _ => None,
    };
    let footprints = kept_pivot_footprints(s)?;
    let reply = edit(s, |cx| {
        let sheet_index = cx.wb.sheet_index(&sheet).ok_or_else(|| bad(CMD, format!("no sheet named `{sheet}`")))?;
        let name = pivot_name(&cx.wb, requested_name, replace)?;
        if area.end.row >= gridcraft_core::MAX_ROWS || area.end.col >= gridcraft_core::MAX_COLS {
            return Err(other("The PivotTable report will not fit on the sheet. Choose a different location."));
        }
        {
            let existing = cx.wb.sheet(sheet_index).ok_or_else(|| bad(CMD, format!("no sheet named `{sheet}`")))?;
            // A replacement may overwrite the cells of its own previous report and no others. Only
            // cells this call actually writes are considered: a page caption is one column wide,
            // so a cell beside it belongs to neither report and is left untouched.
            let own = |at: CellRef| {
                replace && previous.as_ref().is_some_and(|previous| previous.sheet.eq_ignore_ascii_case(&sheet) && previous.cells.contains(at))
            };
            // A legacy (Ctrl+Shift+Enter) array owns its anchor and the cells it spills into, which
            // are displayed values with no stored cell of their own. The commit is structural (a
            // full recalc), so its own `check_arrays` does not run: refuse an overlapping area
            // here, as editing one of those cells directly would be refused.
            // A worksheet table owns its range structurally, whatever its cells contain: the
            // ordinary PivotTable writer refuses this overlap too.
            if let Some(table) = existing.tables.iter().find(|table| table.range.intersects(&area)) {
                return Err(other(format!(
                    "The PivotTable would overlap the table `{}` in {}. Choose a destination outside the table.",
                    table.name,
                    crate::pivot::quote_sheet(&sheet)
                )));
            }
            refuse_legacy_array(existing, &sheet, area)?;
            // An ordinary worksheet PivotTable owns its report area even where its cells are
            // blank: a model report attached over it would be mixed with, and later cleared
            // by, that report's refresh.
            if let Some(pivot) = existing.pivots.iter().find(|pivot| pivot.last_range.is_some_and(|range| range.intersects(&area))) {
                return Err(other(format!(
                    "The PivotTable would overlap the PivotTable `{}` in {}. Choose a destination outside it.",
                    pivot.name,
                    crate::pivot::quote_sheet(&sheet)
                )));
            }
            if let Some((cell, _)) = existing.cells.iter_range(area).find(|(at, cell)| new_cells.contains(*at) && !own(*at) && cell.has_content()) {
                // `replace` overwrites only the cells of the PivotTable's own previous report, so
                // retrying with it cannot clear a cell outside that report: say what does work.
                return Err(other(format!(
                    "There's already data in {}!{}. Clear that cell or choose a different location: a replacement only overwrites the cells of the PivotTable's own previous report.",
                    crate::pivot::quote_sheet(&sheet),
                    cell.a1()
                )));
            }
            // A PivotTable's report owns its footprint even where its cells are blank: a second
            // report anchored on a blank result cell would write its header and totals into the
            // first report. Only the named report being replaced may overlap its own footprint.
            if let Some(footprint) = footprints.iter().find(|footprint| {
                footprint.sheet.eq_ignore_ascii_case(&sheet)
                    && !(replace && footprint.name.eq_ignore_ascii_case(&name))
                    && new_cells.overlaps(&footprint.cells)
            }) {
                return Err(other(format!(
                    "The PivotTable would overlap the PivotTable `{}` in {}. Choose a destination outside it.",
                    footprint.name,
                    crate::pivot::quote_sheet(&sheet)
                )));
            }
        }
        let ids = intern_formats(&mut cx.wb, &formats);
        // `replace` re-applies the pivot: its previous report is cleared first, cell and style
        // alike (the way `edit.clearAll` leaves a cell), so a smaller second report leaves nothing
        // behind for Excel to trip over on refresh. Its page rows go too, then are rewritten below.
        // The stored location only says where the report was: before clearing any cell the new
        // report does not cover, refuse an array there and prove the cell still holds what the
        // previous report wrote, so an edited cell is never cleared silently.
        if let Some(previous) = previous.as_ref()
            && let Some(index) = cx.wb.sheet_index(&previous.sheet)
        {
            let old_sheet = cx.wb.sheet(index).ok_or_else(|| bad(CMD, format!("no sheet named `{}`", previous.sheet)))?;
            refuse_legacy_array(old_sheet, &previous.sheet, previous.area)?;
            // A formula or Python cell can compute the same value the report wrote, so the
            // fingerprint would accept it; ownership also means the cell is still the report's,
            // not user logic that happens to evaluate to the same display.
            if old_sheet
                .cells
                .iter_range(previous.area)
                .any(|(at, cell)| previous.cells.contains(at) && (cell.formula.is_some() || cell.py.is_some()))
            {
                return Err(other(format!(
                    "{} in the previous PivotTable report has a formula or Python code, so re-applying the PivotTable can't clear it safely. Clear those cells or restore the report, then try again.",
                    crate::pivot::quote_sheet(&previous.sheet)
                )));
            }
            // Always verify the stored fingerprint for the previous report's own cells, including
            // the overlap the new report is about to rewrite: an edited literal inside the new
            // footprint must not be overwritten silently either.
            let Some(stored) = previous.fingerprint else {
                return Err(other(format!(
                    "The previous PivotTable report in {} has no stored write evidence, so it can't be cleared safely. Clear the old report or restore the model and try again.",
                    crate::pivot::quote_sheet(&previous.sheet)
                )));
            };
            let actual = report_fingerprint(&previous.cells, |at| old_sheet.cell(at).map(|cell| cell.value.clone()).unwrap_or(CoreValue::Empty));
            if actual != stored {
                return Err(other(format!(
                    "{} in the previous PivotTable report changed since it was written, so re-applying the PivotTable can't clear it safely. Clear those cells or restore the report, then try again.",
                    crate::pivot::quote_sheet(&previous.sheet)
                )));
            }
            let owned_by_table = old_sheet
                .cells
                .iter_range(previous.area)
                .filter(|(cell, _)| previous.cells.contains(*cell))
                .find_map(|(cell, _)| old_sheet.tables.iter().find(|table| table.range.contains(cell)).map(|table| (cell, table.name.clone())));
            if let Some((cell, table)) = owned_by_table {
                return Err(other(format!(
                    "{}!{} in the previous PivotTable report now belongs to the worksheet table `{table}`, so re-applying the PivotTable can't clear it safely. Clear or restore that cells first.",
                    crate::pivot::quote_sheet(&previous.sheet),
                    cell.a1()
                )));
            }
            let cleared: Vec<CellRef> = cx
                .wb
                .sheet(index)
                .map(|sh| sh.cells.iter_range(previous.area).filter(|(cell, _)| previous.cells.contains(*cell)).map(|(cell, _)| cell).collect())
                .unwrap_or_default();
            for cell in &cleared {
                cx.touch(index, *cell);
            }
            let sh = cx.sheet_mut(index)?;
            for cell in cleared {
                sh.remove_cell(cell);
            }
        }
        {
            let sh = cx.sheet_mut(sheet_index)?;
            for (i, row) in pages.iter().enumerate() {
                for (j, text) in row.iter().enumerate() {
                    let cell = CellRef::new(at.row.saturating_add(i as u32), at.col.saturating_add(j as u32));
                    sh.set_cell(cell, Cell::value(CoreValue::text(text.as_str())));
                }
            }
            let labels = label_column_count(spec.layout, spec.row_fields.len());
            apply_formats(sh, body, report.len(), report.first().map_or(0, Vec::len), labels, &ids);
        }
        spec.name = name.clone();
        spec.cache_id = next_cache_id(&cx.wb);
        gridcraft_xlsx::attach_model_pivot(&mut cx.wb, &sheet, body, &spec, &report, model_data.as_deref())
            .map_err(|error| other(format!("the PivotTable could not be written: {error}")))?;
        // The cache records each measure's DAX formula in its extension list (not on the OLAP
        // cache field, where Office forbids `formula`): the readback can prove which column an
        // implicit measure summarizes even when the workbook has no model database.
        store_measure_formulas(&mut cx.wb, &spec);
        let mut marked: Vec<String> = generated.to_vec();
        for (name, (table, formula)) in inherited_generated {
            let Some(current) = spec.measures.iter().find(|measure| measure.name.eq_ignore_ascii_case(name)) else {
                continue;
            };
            let same_table = current.table.trim().eq_ignore_ascii_case(table.trim());
            let same_formula =
                normalize_formula(current.formula.trim().trim_start_matches('=')) == normalize_formula(formula.trim().trim_start_matches('='));
            if same_table && same_formula && !marked.iter().any(|existing| existing.eq_ignore_ascii_case(name)) {
                marked.push(name.clone());
            }
        }
        store_generated_measures(&mut cx.wb, &spec, &marked);
        if package {
            // Validate the package shape before the edit commits; the final bytes are serialized
            // again after commit so they include precision-as-displayed rounding.
            gridcraft_xlsx::write_xlsx(&cx.wb).map_err(|error| other(format!("the workbook could not be written: {error}")))?;
        }
        cx.wb.active_sheet = sheet_index.into();
        *cx.sel = crate::Selection::at(at);
        cx.structural = true;
        let reply = json!({
            "name": name,
            "sheet": sheet,
            "at": at.a1(),
            "rows": report.len(),
            "columns": report.first().map_or(0, Vec::len),
            "values": values.iter().map(|value| value.caption.clone()).collect::<Vec<_>>(),
            // The workbook carries the pivot parts now, so a save keeps them. Excel still cannot
            // refresh without the model database (`xl/model/item.data`), which the report says
            // nothing about.
            "cached": true,
        });
        Ok(reply)
    })?;
    // Commit applies precision-as-displayed after the closure, so fingerprint the finalized cells
    // and serialize the package from the finalized workbook: both must describe the same state.
    let pivot_name = reply["name"].as_str().unwrap_or_default().to_string();
    let sheet_name = reply["sheet"].as_str().unwrap_or_default().to_string();
    let fingerprint = {
        let d = s.doc()?;
        let sheet = d.wb.sheet_index(&sheet_name).and_then(|index| d.wb.sheet(index));
        report_fingerprint(&new_cells, |at| sheet.and_then(|sheet| sheet.cell(at)).map(|cell| cell.value.clone()).unwrap_or(CoreValue::Empty))
    };
    if let Ok(d) = s.doc_mut() {
        store_report_fingerprint(std::sync::Arc::make_mut(&mut d.wb), &pivot_name, fingerprint);
    }
    let package = if package {
        let d = s.doc()?;
        Some(gridcraft_xlsx::write_xlsx(&d.wb).map_err(|error| other(format!("the workbook could not be written: {error}")))?)
    } else {
        None
    };
    Ok((reply, package))
}

// ---------------------------------------------------------------- field list

/// The field-list pane's data: the model's tables, columns, measures and relationships, every model
/// PivotTable the workbook carries, and — for the one `name` selects — what it is built from (axes,
/// filters, values, layout, totals), so the pane can show those checked.
fn field_list_cmd(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(model) = s.dax_model.as_ref() else {
        return Err(bad(CMD_FIELDS, "no data model loaded"));
    };
    // An empty `name` is no name: the pane asks for a pivot by the name the command reported.
    let name = match p.get("name") {
        None | Some(Json::Null) => None,
        Some(Json::String(name)) => Some(name.trim()).filter(|name| !name.is_empty()),
        Some(_) => return Err(bad(CMD_FIELDS, "`name` must be a string")),
    };
    let data_model = model;
    let model = model_json(data_model);
    let parts = read_pivots(s)?;
    let pivots: Vec<Json> = parts
        .iter()
        .map(|part| {
            // `at` is the body's top-left; the pane also needs the whole report (page-field rows
            // included) to know whether the active cell is inside the pivot.
            let body = kept_location_ref(s, &part.spec.name).unwrap_or_else(|| RangeRef::cell(part.location));
            let page_rows = u32::try_from(part.spec.filters.len().saturating_mul(PAGE_ROWS)).unwrap_or(u32::MAX);
            let area = RangeRef::new(CellRef::new(body.start.row.saturating_sub(page_rows), body.start.col), body.end);
            json!({"name": part.spec.name, "sheet": part.sheet, "at": part.location.a1(), "range": area.a1()})
        })
        .collect();
    // Names are unique case-insensitively (the command refuses a duplicate), so the first match is
    // the one asked for; a name that is not there is `null`, not an error: the pane polls.
    let selected = name
        .and_then(|name| parts.iter().find(|part| part.spec.name.eq_ignore_ascii_case(name)))
        .map(|part| selected_json(data_model, part, &measure_formulas(s, &part.spec.name)));
    Ok(json!({"pivots": pivots, "model": model, "selected": selected}))
}

/// The measure formulas the selected PivotTable's cache keeps, keyed by lowercased measure name.
///
/// The pivot cache only names a measure; the formula is what proves which column an implicit
/// measure summarizes (`SUM(Sales[Amount])` vs `SUM(Sales[Amount2])`). Two pivots can carry the
/// same implicit caption over different columns, so only the selected pivot's own cache answers;
/// the model database (`xl/model/item.data`) is the fallback for measures its cache does not
/// carry. The cache stores each formula in its definition's `<extLst>` extension rather than on
/// the OLAP `cacheField`, where Office forbids `formula` (MS-OI29500 §18.10.1.3 note j).
fn measure_formulas(s: &Session, pivot: &str) -> BTreeMap<String, String> {
    let mut formulas = BTreeMap::new();
    let Ok(d) = s.doc() else { return formulas };
    let Some(preserved) = d.wb.preserved.as_ref() else { return formulas };
    if let Some(cache_part) = pivot_cache_part_for(&d.wb, pivot)
        && let Some(part) = preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case(&cache_part))
        && let Ok(xml) = std::str::from_utf8(&part.data)
    {
        collect_measure_formulas(xml, &mut formulas);
    }
    if let Some(part) = preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case(MODEL_DATA_PART))
        && let Ok(measures) = gridcraft_dax::model_file::read_measures(&part.data)
    {
        for measure in measures {
            formulas.entry(measure.name.to_ascii_lowercase()).or_insert_with(|| measure.formula.trim().to_string());
        }
    }
    formulas
}

/// The cache definition extension carrying each measure's DAX formula.
///
/// `cacheField/@formula` is forbidden on OLAP PivotCaches (MS-OI29500 §18.10.1.3 note j) and the
/// model connection makes every data-model cache OLAP-backed; the cache definition's `<extLst>`
/// is the schema's place for producer metadata, which Excel keeps and ignores.
const MEASURE_FORMULAS_EXT_URI: &str = "{5A0C7E36-3D9B-4E62-B1F4-8C2D6A9E7F10}";
/// The namespace of the measure elements inside [`MEASURE_FORMULAS_EXT_URI`].
const MEASURE_FORMULAS_NS: &str = "https://gridcraft.app/xml/pivot-cache/measures";

/// Records the measure names and formulas in the cache definition's extension metadata.
fn collect_measure_formulas(xml: &str, out: &mut BTreeMap<String, String>) {
    let open = format!("<ext uri=\"{MEASURE_FORMULAS_EXT_URI}\"");
    let Some(start) = xml.find(&open) else { return };
    let Some(end) = xml.get(start..).and_then(|rest| rest.find("</ext>")).map(|at| start + at) else { return };
    let body = &xml[start..end];
    let mut from = 0usize;
    while let Some(found) = body.get(from..).and_then(|rest| rest.find("<gc:measure")) {
        let after_name = from + found + "<gc:measure".len();
        let Some(rest) = body.get(after_name..) else { break };
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') {
            from = after_name;
            continue;
        }
        let Some(tag_end) = start_tag_end(body, after_name) else { break };
        let attributes = tag_attributes(&body[after_name..tag_end]);
        if let (Some(name), Some(formula)) = (tag_attribute(&attributes, "name"), tag_attribute(&attributes, "formula"))
            && !name.trim().is_empty()
            && !formula.trim().is_empty()
        {
            out.entry(name.trim().to_ascii_lowercase()).or_insert_with(|| formula.trim().to_string());
        }
        from = tag_end + 1;
    }
}

/// Resolves a relationship target from `base_part` (a POSIX part path) to a package part name.
fn resolve_part_target(base_part: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_string();
    }
    // Attached parts keep resolved package names such as `xl/pivotCache/...`; only relative
    // package targets (containing `..`) need resolving against the pivot table's directory.
    if target.starts_with("xl/") {
        return target.to_string();
    }
    let mut parts: Vec<&str> = base_part.split('/').collect();
    parts.pop();
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            segment => parts.push(segment),
        }
    }
    parts.join("/")
}

/// Kept workbook and worksheet parts, in workbook-first order with names deduplicated.
fn all_preserved_parts(wb: &Workbook) -> Vec<&gridcraft_model::preserved::PreservedPart> {
    let mut parts = Vec::new();
    for preserved in wb.preserved.as_deref().into_iter().chain(wb.sheets.iter().filter_map(|sheet| sheet.preserved.as_deref())) {
        for part in &preserved.parts {
            if !parts.iter().any(|existing: &&gridcraft_model::preserved::PreservedPart| existing.name.eq_ignore_ascii_case(&part.name)) {
                parts.push(part);
            }
        }
    }
    parts
}

/// The kept cache definition part backing the named model PivotTable.
fn pivot_cache_part_for(wb: &Workbook, name: &str) -> Option<String> {
    for part in all_preserved_parts(wb) {
        if !is_pivot_table_part(&part.name) {
            continue;
        }
        let Ok(xml) = std::str::from_utf8(&part.data) else { continue };
        let Some(defined) = element_attribute(xml, "pivotTableDefinition", "name") else { continue };
        if !defined.eq_ignore_ascii_case(name) {
            continue;
        }
        let rel = part.rels.iter().find(|rel| !rel.external && rel.rel_type.ends_with("/pivotCacheDefinition"))?;
        return Some(resolve_part_target(&part.name, &rel.target));
    }
    None
}

fn store_measure_formulas_in(preserved: &mut gridcraft_model::preserved::Preserved, cache_part: &str, measures: &[(String, String)]) -> bool {
    let Some(part) = preserved.parts.iter_mut().find(|part| part.name.eq_ignore_ascii_case(cache_part)) else { return false };
    let Ok(xml) = std::str::from_utf8(&part.data) else { return false };
    let Some(rewritten) = with_measure_formulas(xml, measures) else { return false };
    part.data = Arc::from(rewritten.into_bytes());
    true
}

/// Stores each measure's DAX formula in the PivotTable cache definition's extension metadata.
fn store_measure_formulas(wb: &mut Workbook, spec: &ModelPivotSpec) {
    let Some(cache_part) = pivot_cache_part_for(wb, &spec.name) else { return };
    let measures: Vec<(String, String)> = spec
        .measures
        .iter()
        .filter(|measure| !measure.formula.trim().is_empty())
        .map(|measure| (measure.name.clone(), measure.formula.trim().to_string()))
        .collect();
    if measures.is_empty() {
        return;
    }
    if let Some(preserved) = wb.preserved.as_mut()
        && store_measure_formulas_in(Arc::make_mut(preserved), &cache_part, &measures)
    {
        return;
    }
    for index in 0..wb.sheets.len() {
        let Some(preserved) = wb.sheet_mut(index).and_then(|sheet| sheet.preserved.as_mut()) else { continue };
        if store_measure_formulas_in(Arc::make_mut(preserved), &cache_part, &measures) {
            return;
        }
    }
}

/// Inserts the measure-formula extension into the cache definition's `<extLst>`; `None` when the
/// XML already carries it unchanged.
const REPORT_FINGERPRINT_EXT_URI: &str = "{2D2C8F1B-6A4E-4B7A-9D3E-5F8C1A7B4E62}";
const GENERATED_MEASURES_EXT_URI: &str = "{7E1B9C42-5A3D-4F8B-A6C2-1D9E4B7F3A56}";

/// Records which value measures this writer generated, so a reload can exclude exactly those
/// embedded definitions instead of inferring provenance from aggregate syntax.
fn store_generated_measures(wb: &mut Workbook, spec: &ModelPivotSpec, names: &[String]) {
    if names.is_empty() {
        return;
    }
    let Some(cache_part) = pivot_cache_part_for(wb, &spec.name) else { return };
    let Some(preserved) = wb.preserved.as_mut() else { return };
    let preserved = Arc::make_mut(preserved);
    let Some(part) = preserved.parts.iter_mut().find(|part| part.name.eq_ignore_ascii_case(&cache_part)) else { return };
    let Ok(xml) = std::str::from_utf8(&part.data) else { return };
    if let Some(rewritten) = with_generated_measures(xml, names) {
        part.data = Arc::from(rewritten.into_bytes());
    }
}

fn read_generated_measures(s: &Session, pivot: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let Ok(d) = s.doc() else { return out };
    let Some(cache_part) = pivot_cache_part_for(&d.wb, pivot) else { return out };
    let Some(part) = all_preserved_parts(&d.wb).into_iter().find(|part| part.name.eq_ignore_ascii_case(&cache_part)) else { return out };
    let Ok(xml) = std::str::from_utf8(&part.data) else { return out };
    let open = format!("<ext uri=\"{GENERATED_MEASURES_EXT_URI}\"");
    let Some(start) = xml.find(&open) else { return out };
    let Some(end) = xml.get(start..).and_then(|rest| rest.find("</ext>")).map(|offset| start + offset) else { return out };
    let body = &xml[start..end];
    let mut from = 0usize;
    while let Some(found) = body.get(from..).and_then(|rest| rest.find("<gc:generated name=\"")) {
        let at = from + found + "<gc:generated name=\"".len();
        let Some(value) = body.get(at..).and_then(|rest| rest.split('"').next()) else { break };
        if !value.is_empty() {
            out.insert(decode_entities(value).to_ascii_lowercase());
        }
        from = at + value.len();
    }
    out
}

/// The marked generated definitions of the pivot being replaced, with the table and formula they
/// had when the marker was written. A marker is inherited only while the current spec still has
/// that same definition, so an explicit measure cannot borrow generated provenance.
fn inherited_generated_definitions(s: &Session, pivot: &str) -> BTreeMap<String, (String, String)> {
    let marked = read_generated_measures(s, pivot);
    if marked.is_empty() {
        return BTreeMap::new();
    }
    let Ok(parts) = read_pivots(s) else { return BTreeMap::new() };
    let Some(part) = parts.into_iter().find(|part| part.spec.name.eq_ignore_ascii_case(pivot)) else {
        return BTreeMap::new();
    };
    let formulas = measure_formulas(s, &part.spec.name);
    marked
        .into_iter()
        .filter_map(|name| {
            let measure = part.spec.measures.iter().find(|measure| measure.name.eq_ignore_ascii_case(&name))?;
            let formula = formulas.get(&name.to_ascii_lowercase())?;
            Some((name, (measure.table.clone(), formula.clone())))
        })
        .collect()
}

fn with_generated_measures(xml: &str, names: &[String]) -> Option<String> {
    let mut ext = format!("<ext uri=\"{GENERATED_MEASURES_EXT_URI}\" xmlns:gc=\"https://gridcraft.app/xml/pivot-cache/generated\">");
    for name in names {
        ext.push_str(&format!("<gc:generated name=\"{}\"/>", encode_attr(name)));
    }
    ext.push_str("</ext>");
    let open = format!("<ext uri=\"{GENERATED_MEASURES_EXT_URI}\"");
    let rewritten = if let Some(start) = xml.find(&open) {
        let end = start + xml.get(start..)?.find("</ext>")? + "</ext>".len();
        format!("{}{}{}", &xml[..start], ext, &xml[end..])
    } else if let Some(close) = xml.rfind("</extLst>") {
        format!("{}{}{}", &xml[..close], ext, &xml[close..])
    } else {
        let close = xml.rfind("</pivotCacheDefinition>")?;
        format!("{}<extLst>{ext}</extLst>{}", &xml[..close], &xml[close..])
    };
    (rewritten != xml).then_some(rewritten)
}

/// Stores the fingerprint of the values this report wrote in its cache definition, so a later
/// replacement can prove the cells are still the report's without re-rendering today's model.
fn store_report_fingerprint(wb: &mut Workbook, pivot: &str, fingerprint: u64) {
    let Some(cache_part) = pivot_cache_part_for(wb, pivot) else { return };
    let Some(preserved) = wb.preserved.as_mut() else { return };
    let preserved = Arc::make_mut(preserved);
    let Some(part) = preserved.parts.iter_mut().find(|part| part.name.eq_ignore_ascii_case(&cache_part)) else { return };
    let Ok(xml) = std::str::from_utf8(&part.data) else { return };
    if let Some(rewritten) = with_report_fingerprint(xml, fingerprint) {
        part.data = Arc::from(rewritten.into_bytes());
    }
}

/// The fingerprint stored in the named pivot's cache definition, when it carries one.
fn read_report_fingerprint(s: &Session, pivot: &str) -> Option<u64> {
    let d = s.doc().ok()?;
    let cache_part = pivot_cache_part_for(&d.wb, pivot)?;
    let preserved = d.wb.preserved.as_ref()?;
    let part = preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case(&cache_part))?;
    let xml = std::str::from_utf8(&part.data).ok()?;
    let open = format!("<ext uri=\"{REPORT_FINGERPRINT_EXT_URI}\"");
    let start = xml.find(&open)?;
    let end = xml.get(start..)?.find("</ext>").map(|offset| start + offset)?;
    let body = &xml[start..end];
    let at = body.find("fingerprint=\"")? + "fingerprint=\"".len();
    let value = body.get(at..)?.split('"').next()?;
    value.parse().ok()
}

fn with_report_fingerprint(xml: &str, fingerprint: u64) -> Option<String> {
    let ext = format!(
        "<ext uri=\"{REPORT_FINGERPRINT_EXT_URI}\" xmlns:gc=\"https://gridcraft.app/xml/pivot-cache/report\"><gc:report fingerprint=\"{fingerprint}\"/></ext>"
    );
    let open = format!("<ext uri=\"{REPORT_FINGERPRINT_EXT_URI}\"");
    let rewritten = if let Some(start) = xml.find(&open) {
        let end = start + xml.get(start..)?.find("</ext>")? + "</ext>".len();
        format!("{}{}{}", &xml[..start], ext, &xml[end..])
    } else if let Some(close) = xml.rfind("</extLst>") {
        format!("{}{}{}", &xml[..close], ext, &xml[close..])
    } else {
        let close = xml.rfind("</pivotCacheDefinition>")?;
        format!("{}<extLst>{ext}</extLst>{}", &xml[..close], &xml[close..])
    };
    (rewritten != xml).then_some(rewritten)
}

fn with_measure_formulas(xml: &str, measures: &[(String, String)]) -> Option<String> {
    let mut ext = format!("<ext uri=\"{MEASURE_FORMULAS_EXT_URI}\" xmlns:gc=\"{MEASURE_FORMULAS_NS}\">");
    for (name, formula) in measures {
        ext.push_str(&format!("<gc:measure name=\"{}\" formula=\"{}\"/>", encode_attr(name), encode_attr(formula)));
    }
    ext.push_str("</ext>");
    let open = format!("<ext uri=\"{MEASURE_FORMULAS_EXT_URI}\"");
    let rewritten = if let Some(start) = xml.find(&open) {
        let end = start + xml.get(start..)?.find("</ext>")? + "</ext>".len();
        format!("{}{}{}", &xml[..start], ext, &xml[end..])
    } else if let Some(close) = xml.rfind("</extLst>") {
        format!("{}{}{}", &xml[..close], ext, &xml[close..])
    } else {
        let close = xml.rfind("</pivotCacheDefinition>")?;
        format!("{}<extLst>{ext}</extLst>{}", &xml[..close], &xml[close..])
    };
    (rewritten != xml).then_some(rewritten)
}

/// `value` escaped for a double-quoted XML attribute.
fn encode_attr(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The byte offset of the `>` ending a start tag whose body begins at `from`, skipping quoted
/// attribute values.
fn start_tag_end(xml: &str, from: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    let mut cursor = from;
    let mut quote: Option<u8> = None;
    while let Some(&byte) = bytes.get(cursor) {
        match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return Some(cursor),
                _ => {}
            },
        }
        cursor += 1;
    }
    None
}

/// Every model PivotTable the workbook carries, read from its kept (pass-through) pivot parts.
///
/// The parts a save would write are already in the workbook ([`gridcraft_xlsx::attach_model_pivot`]
/// puts them there), so parsing them directly answers the field list without zipping every sheet
/// on each workbook edit. No open document carries none; a part that cannot be parsed is an engine
/// error, so a broken workbook is reported instead of the pane silently showing an empty list.
fn read_pivots(s: &Session) -> Result<Vec<ModelPivotPartInfo>> {
    let Ok(d) = s.doc() else { return Ok(Vec::new()) };
    let (parts, _report) = gridcraft_xlsx::read_kept_model_pivots(&d.wb)
        .map_err(|error| other(format!("the workbook's PivotTable definitions could not be read: {error}")))?;
    Ok(parts)
}

/// The stored grouping source of the named kept PivotTable, when it has one.
fn kept_pivot_source(s: &Session, name: &str) -> Option<String> {
    read_pivots(s).ok()?.into_iter().find(|part| part.spec.name.eq_ignore_ascii_case(name))?.spec.source
}

/// One existing PivotTable's report footprint: the page rows and body rectangle it wrote.
struct ReportFootprint {
    name: String,
    sheet: String,
    cells: ReportCells,
}

/// Every kept model PivotTable's footprint, so a new report cannot anchor inside another report's
/// cells just because the overlapping cells happen to be blank.
fn kept_pivot_footprints(s: &Session) -> Result<Vec<ReportFootprint>> {
    let mut out = Vec::new();
    for part in read_pivots(s)? {
        let body = kept_location_ref(s, &part.spec.name).unwrap_or_else(|| RangeRef::cell(part.location));
        let pages = page_rows_for(&part.spec);
        let page_top = CellRef::new(body.start.row.saturating_sub(pages.len() as u32), body.start.col);
        out.push(ReportFootprint { name: part.spec.name, sheet: part.sheet, cells: ReportCells::new(page_top, pages, body) });
    }
    Ok(out)
}

/// The `(name, formula)` of every measure the workbook's kept model PivotTables declare.
///
/// A pivot's cache definition carries the whole measure set it was written with, implicit measures
/// included, and its extension metadata records each formula ([`measure_formulas`]); this is how a
/// later call learns the names earlier calls took and what they mean. A workbook whose parts cannot
/// be read contributes no entry. A measure with no formula in its cache or model database is still
/// returned with `None`, so a later implicit measure reserves its name: an unknown formula is never
/// assumed to match.
fn kept_pivot_measures(s: &Session) -> Vec<(String, Option<String>)> {
    let Ok(d) = s.doc() else { return Vec::new() };
    gridcraft_xlsx::read_kept_model_pivots(&d.wb)
        .map(|(parts, _report)| {
            parts
                .into_iter()
                .flat_map(|part| {
                    let formulas = measure_formulas(s, &part.spec.name);
                    part.spec
                        .measures
                        .into_iter()
                        .map(|measure| {
                            let formula = formulas.get(&measure.name.to_ascii_lowercase()).cloned();
                            (measure.name, formula)
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A cell of a legacy (Ctrl+Shift+Enter) array that intersects `area`.
///
/// The array owns its anchor and the cells it spills into, which are displayed values with no
/// stored cell of their own; a structural commit's `check_arrays` does not run, so a writer must
/// refuse the overlap itself.
fn legacy_array_cell(sheet: &Sheet, area: RangeRef) -> Option<CellRef> {
    sheet.spill_ranges.iter().find_map(|(&anchor, _)| {
        let array = sheet.cell(anchor).and_then(|cell| cell.formula.as_ref()).and_then(|formula| formula.array)?;
        if array.start != anchor || !array.intersects(&area) {
            return None;
        }
        Some(CellRef::new(array.start.row.max(area.start.row), array.start.col.max(area.start.col)))
    })
}

/// Refuses `area` when a legacy array owns any of its cells, naming the first such cell.
fn refuse_legacy_array(sheet: &Sheet, sheet_name: &str, area: RangeRef) -> Result<()> {
    if let Some(cell) = legacy_array_cell(sheet, area) {
        return Err(other(format!(
            "You can't change part of an array: {}!{} is in a multi-cell array formula. Clear the array or choose a different location.",
            crate::pivot::quote_sheet(sheet_name),
            cell.a1()
        )));
    }
    Ok(())
}

/// Whether a cell still holds the constant value the previous report wrote at its position: an
/// empty expected cell has no content, and any other cell is that same value with no formula or
/// Python code the user put there instead.
#[allow(dead_code)]
fn report_cell_matches(cell: &Cell, expected: &CoreValue) -> bool {
    if matches!(expected, CoreValue::Empty) {
        return !cell.has_content();
    }
    cell.formula.is_none() && cell.py.is_none() && cell.value == *expected
}

/// The named model PivotTable's previous report: the sheet, the rectangle it occupied (page-field
/// rows included), and — when the kept definition still renders against the session model — the
/// content it wrote there, row-major over the rectangle.
///
/// A named `replace` clears that rectangle before writing the new report: a report of a different
/// shape would otherwise leave cells behind, and Excel's refresh of the PivotTable then fails with
/// `#SPILL!` at its anchor. The stored location only says where the report was, not that every cell
/// in it is still the report's: a cell edited since, or a legacy array placed there, must not be
/// cleared silently.
struct PreviousReport {
    sheet: String,
    area: RangeRef,
    /// Fingerprint of the values the previous report wrote, stored with its cache. `None` for a
    /// foreign pivot: its cells cannot be proven safe to clear.
    fingerprint: Option<u64>,
    cells: ReportCells,
}

/// The cells a report actually writes: one text cell per page row (column 0 only) and the body
/// rectangle. Cells in the body's bounding rectangle but beside a narrow page caption are not part
/// of the report, so a replacement must leave them alone rather than clear or verify them.
struct ReportCells {
    page_top: CellRef,
    pages: Vec<Vec<String>>,
    body: RangeRef,
}

impl ReportCells {
    fn new(page_top: CellRef, pages: Vec<Vec<String>>, body: RangeRef) -> ReportCells {
        ReportCells { page_top, pages, body }
    }

    /// Every cell the report wrote, in a stable order (page rows first, then the body).
    fn for_each_cell(&self, mut visit: impl FnMut(CellRef)) {
        self.for_each_page_cell(&mut visit);
        for row in self.body.start.row..=self.body.end.row {
            for col in self.body.start.col..=self.body.end.col {
                visit(CellRef::new(row, col));
            }
        }
    }

    fn for_each_page_cell(&self, mut visit: impl FnMut(CellRef)) {
        for (row, cells) in self.pages.iter().enumerate() {
            for (col, text) in cells.iter().enumerate() {
                if !text.is_empty() {
                    visit(CellRef::new(self.page_top.row + row as u32, self.page_top.col + col as u32));
                }
            }
        }
    }

    /// Whether any cell either report writes lies inside the other.
    fn overlaps(&self, other: &ReportCells) -> bool {
        if self.body.intersects(&other.body) {
            return true;
        }
        let mut hit = false;
        self.for_each_page_cell(|at| {
            if other.contains(at) {
                hit = true;
            }
        });
        if hit {
            return true;
        }
        other.for_each_page_cell(|at| {
            if self.contains(at) {
                hit = true;
            }
        });
        hit
    }

    fn contains(&self, at: CellRef) -> bool {
        if self.body.contains(at) {
            return true;
        }
        if at.row < self.page_top.row || at.col < self.page_top.col {
            return false;
        }
        let Some(row) = self.pages.get((at.row - self.page_top.row) as usize) else {
            return false;
        };
        row.get((at.col - self.page_top.col) as usize).is_some_and(|text| !text.is_empty())
    }

    /// Whether every cell of `self` is overwritten by `new`: used to skip rendering the old report
    /// when the replacement covers all of it.
    #[allow(dead_code)]
    fn covered_by(&self, new: &ReportCells) -> bool {
        new.body.contains(self.body.start)
            && new.body.contains(self.body.end)
            && (0..self.pages.len()).all(|row| {
                let cells = &self.pages[row];
                (0..cells.len())
                    .all(|col| cells[col].is_empty() || new.contains(CellRef::new(self.page_top.row + row as u32, self.page_top.col + col as u32)))
            })
    }
}

/// The previous report of the named model PivotTable, from its kept definition's `<location ref>`
/// (the reader only reports the body's top-left; the page fields above it take two rows each, as
/// the writer lays them out) and a render of that definition against the session model.
fn previous_report(s: &mut Session, name: &str) -> Result<Option<PreviousReport>> {
    let Some(part) = read_pivots(s)?.into_iter().find(|part| part.spec.name.eq_ignore_ascii_case(name)) else {
        return Ok(None);
    };
    let body = kept_location_ref(s, &part.spec.name).unwrap_or_else(|| RangeRef::cell(part.location));
    let page_rows = u32::try_from(part.spec.filters.len().saturating_mul(PAGE_ROWS)).unwrap_or(u32::MAX);
    let area = RangeRef::new(CellRef::new(body.start.row.saturating_sub(page_rows), body.start.col), body.end);
    let pages = page_rows_for(&part.spec);
    // A rectangle outside the sheet, or a body bigger than the report budget, is not one this
    // command wrote: leave it alone rather than wiping an arbitrary part of the sheet. Page rows
    // are counted separately, exactly as creation leaves them outside `report_grid`'s body budget.
    if area.end.row >= gridcraft_core::MAX_ROWS || area.end.col >= gridcraft_core::MAX_COLS || !report_within_budget(body, &pages) {
        return Ok(None);
    }
    let cells = ReportCells::new(CellRef::new(body.start.row.saturating_sub(page_rows), body.start.col), pages, body);
    let fingerprint = read_report_fingerprint(s, &part.spec.name);
    Ok(Some(PreviousReport { sheet: part.sheet, area, fingerprint, cells }))
}

/// FNV-1a over the report's written cells; the same walk over today's cells proves they are
/// unchanged since the write, independent of any later model edit.
fn report_fingerprint(cells: &ReportCells, value: impl Fn(CellRef) -> CoreValue) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    cells.for_each_cell(|at| mix(format!("{:?}", value(at)).as_bytes()));
    hash
}

/// The content the previous report wrote over `area`: its page rows above the body, then the
/// rendered grid. Kept for the unit tests that exercise the renderer directly.
#[allow(dead_code)]
fn previous_grid(s: &mut Session, spec: &ModelPivotSpec, area: RangeRef) -> Option<Vec<Vec<CoreValue>>> {
    let pivot = pivot_from_spec(s.dax_model.as_ref()?, spec)?;
    let base = s.dax_model.as_ref()?.measures.len();
    let formulas = measure_formulas(s, &spec.name);
    let mut extended = true;
    if let Some(model) = s.dax_model.as_mut() {
        for value in &spec.values {
            if model.measure_index(&value.measure).is_some() {
                continue;
            }
            // A value not in the session model is an implicit measure from the kept cache: its
            // formula is what it summed, so rebuild it to render the report the way it was written.
            let Some(formula) = formulas.get(&value.measure.to_ascii_lowercase()).cloned() else {
                extended = false;
                break;
            };
            let table = spec.measures.iter().find(|measure| measure.name.eq_ignore_ascii_case(&value.measure)).map(|measure| measure.table.clone());
            let Some(expr) = parse_expression(&formula).ok() else {
                extended = false;
                break;
            };
            model.measures.push(Measure { name: value.measure.clone(), formula, table, format: None, expr: Some(expr) });
        }
    }
    let report =
        if extended { s.dax_model.as_ref().and_then(|model| pivot.render(model).ok()).and_then(|table| report_grid(&table).ok()) } else { None };
    if let Some(model) = s.dax_model.as_mut() {
        model.measures.truncate(base);
    }
    let report = report?;
    let height = usize::try_from(area.end.row.saturating_sub(area.start.row)).ok()?.saturating_add(1);
    let width = usize::try_from(area.end.col.saturating_sub(area.start.col)).ok()?.saturating_add(1);
    if height.saturating_mul(width) > MAX_REPORT_CELLS {
        return None;
    }
    let mut grid = vec![vec![CoreValue::Empty; width]; height];
    let pages = page_rows_for(spec);
    for (row_index, row) in pages.iter().enumerate() {
        for (col_index, text) in row.iter().enumerate() {
            if let Some(slot) = grid.get_mut(row_index).and_then(|row| row.get_mut(col_index)) {
                *slot = CoreValue::text(text.as_str());
            }
        }
    }
    for (row_index, row) in report.iter().enumerate() {
        for (col_index, value) in row.iter().enumerate() {
            if let Some(slot) = grid.get_mut(pages.len() + row_index).and_then(|row| row.get_mut(col_index)) {
                *slot = value.clone();
            }
        }
    }
    Some(grid)
}

/// The PivotTable the kept definition describes, so a replacement can render the report it wrote.
fn pivot_from_spec(model: &DataModel, spec: &ModelPivotSpec) -> Option<PivotTable> {
    let values: Vec<String> = spec.values.iter().map(|value| value.measure.clone()).collect();
    let source = spec.source.as_deref().map(str::trim).filter(|source| !source.is_empty()).map(str::to_string).or_else(|| values.first().cloned())?;
    // The grouping table is the one the axes are bound against, not necessarily the table of the
    // first Values measure (Power Pivot lets a constant measure over one table supply Values while
    // another table's measure supplies grouping). Prefer an axis field's table, then the source
    // measure's own table.
    let source_table = spec
        .row_fields
        .first()
        .or_else(|| spec.column_fields.first())
        .map(|field| field.table.clone())
        .filter(|table| !table.trim().is_empty())
        .or_else(|| {
            spec.measures
                .iter()
                .find(|measure| measure.name.eq_ignore_ascii_case(&source))
                .map(|measure| measure.table.clone())
                .filter(|table| !table.trim().is_empty())
        });
    let mut pivot = PivotTable::new(spec.name.clone(), source);
    pivot.values = values;
    pivot.source_table = source_table;
    pivot.row_fields = spec.row_fields.iter().map(field_text).collect();
    pivot.column_fields = spec.column_fields.iter().map(field_text).collect();
    pivot.filters = spec.filters.iter().map(|filter| spec_filter(model, filter)).collect();
    pivot.layout = match spec.layout {
        ModelPivotLayout::Compact => PivotLayout::Compact,
        ModelPivotLayout::Outline => PivotLayout::Outline,
        ModelPivotLayout::Tabular => PivotLayout::Tabular,
    };
    pivot.row_subtotals = spec.row_subtotals;
    pivot.column_subtotals = spec.column_subtotals;
    pivot.grand_totals = spec.grand_totals;
    Some(pivot)
}

/// A cache filter as the renderer reads it: the field as `Table[Column]`, the allowed members in
/// the model's own scalar variants, and blank restored when the cache stores it as a flag.
fn spec_filter(model: &DataModel, filter: &ModelPivotFilter) -> PivotFilter {
    let field = field_text(&filter.field);
    if filter.all {
        return PivotFilter::all(field);
    }
    let lookup = numeric_lookup(model, &filter.field);
    let mut allowed: Vec<Scalar> = filter.allowed.iter().map(|value| filter_value(&lookup, value)).collect();
    if filter.include_blank && !allowed.iter().any(|value| matches!(value, Scalar::Blank)) {
        allowed.push(Scalar::Blank);
    }
    PivotFilter { field, allowed, all: false }
}

/// One indexed pass over a numeric column, keyed by the `f64` the cache stores.
///
/// `None` means the rounded key names more than one distinct model scalar, so the cache alone
/// cannot recover which variant the column held; the caller keeps the cached number in that case.
fn numeric_lookup(model: &DataModel, field: &ModelPivotFieldRef) -> BTreeMap<u64, Option<Scalar>> {
    let mut out = BTreeMap::new();
    let Some(table_index) = model.table_index(&field.table) else {
        return out;
    };
    let Some(column) = model.column_index(table_index, &field.column) else {
        return out;
    };
    let Some(table) = model.tables.get(table_index) else {
        return out;
    };
    for candidate in table.rows.iter().filter_map(|row| row.get(column)).filter(|value| scalar_number(value).is_some()) {
        let key = scalar_number(candidate).unwrap_or_default().to_bits();
        out.entry(key)
            .and_modify(|slot: &mut Option<Scalar>| {
                if slot.as_ref() != Some(candidate) {
                    *slot = None;
                }
            })
            .or_insert_with(|| Some(candidate.clone()));
    }
    out
}

/// A cache scalar as a model scalar. The cache stores every number as `f64`; recover the variant
/// the column holds when the rounded key is unambiguous, otherwise keep the cached number.
fn filter_value(lookup: &BTreeMap<u64, Option<Scalar>>, value: &ModelPivotScalar) -> Scalar {
    match value {
        ModelPivotScalar::Blank => Scalar::Blank,
        ModelPivotScalar::Boolean(flag) => Scalar::Boolean(*flag),
        ModelPivotScalar::Text(text) => Scalar::String(text.clone()),
        ModelPivotScalar::Number(number) => lookup.get(&number.to_bits()).and_then(|slot| slot.clone()).unwrap_or(Scalar::Decimal(*number)),
    }
}

/// The `<location ref>` of the kept PivotTable definition called `name` (case-insensitively): the
/// report's body, which the writer records as a range.
fn kept_location_ref(s: &Session, name: &str) -> Option<RangeRef> {
    let d = s.doc().ok()?;
    for part in all_preserved_parts(&d.wb) {
        if !is_pivot_table_part(&part.name) {
            continue;
        }
        let Ok(xml) = std::str::from_utf8(&part.data) else { continue };
        // The root element's `name` comes before any child's, so the first match is the definition's.
        let Some(defined) = attribute_value(xml, "name=\"") else { continue };
        if !defined.eq_ignore_ascii_case(name) {
            continue;
        }
        return element_attribute(xml, "location", "ref").and_then(|reference| RangeRef::parse(&reference));
    }
    None
}

/// Whether `name` is a kept PivotTable definition part (`xl/pivotTables/*.xml`, not its rels).
///
/// A kept part whose name collided when it was written is renamed `pivotTable1_2.xml`, so the
/// stem's numeric suffix cannot identify a definition part.
fn is_pivot_table_part(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("xl/pivottables/") && !lower.contains("/_rels/") && lower.ends_with(".xml")
}

/// The value of the first `key="value"` pair in `xml`, where `key` ends at its opening quote.
fn attribute_value(xml: &str, key: &str) -> Option<String> {
    let rest = xml.get(xml.find(key)?.saturating_add(key.len())..)?;
    let raw = rest.get(..rest.find('"')?)?;
    Some(decode_entities(raw))
}

/// The standard XML entities, decoded: a PivotTable named `R&D` (written `R&amp;D`) matches the
/// name the caller asked for. `&amp;` is decoded last so `&amp;lt;` stays `&lt;`.
fn decode_entities(raw: &str) -> String {
    raw.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The value of `key` in the first `<element …>` start tag in `xml`, wherever it sits among the
/// tag's attributes and whichever quote style it uses.
///
/// `attribute_value` needs `key="` to be the attribute's first characters, so it misses a
/// `<location sht="Sheet1" ref="A3:C7"/>`; and a raw `<` cannot appear inside an attribute value,
/// so the tag ends at the next one.
fn element_attribute(xml: &str, element: &str, key: &str) -> Option<String> {
    let tag = format!("<{element}");
    let mut from = 0usize;
    while let Some(found) = xml.get(from..)?.find(&tag) {
        let start = from + found + tag.len();
        let rest = xml.get(start..)?;
        // A start tag, not a longer name that begins the same way.
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '>') {
            from = start;
            continue;
        }
        let attributes = &rest[..rest.find('<').unwrap_or(rest.len())];
        if let Some((_, value)) = tag_attributes(attributes).into_iter().find(|(name, _)| name == key) {
            return Some(value);
        }
        from = start;
    }
    None
}

/// The decoded value of `key` among a start tag's parsed attributes.
fn tag_attribute<'a>(attributes: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
}

/// The attributes of a start tag's body (after the element name): name, optional whitespace, `=`,
/// optional whitespace and a quoted value. Entities are decoded; malformed tails stop the scan.
fn tag_attributes(attributes: &str) -> Vec<(String, String)> {
    let bytes = attributes.as_bytes();
    let skip_ws = |mut cursor: usize| {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        cursor
    };
    let mut cursor = 0usize;
    let mut parsed = Vec::new();
    loop {
        cursor = skip_ws(cursor);
        if cursor >= bytes.len() || bytes[cursor] == b'>' {
            break;
        }
        // An attribute name runs to whitespace, `=` or the end of the tag.
        let name_start = cursor;
        while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() && bytes[cursor] != b'=' && bytes[cursor] != b'>' && bytes[cursor] != b'/'
        {
            cursor += 1;
        }
        let name = &attributes[name_start..cursor];
        if name.is_empty() {
            // `/` (the self-closing slash) or a stray byte: step over it rather than spin.
            cursor += 1;
            continue;
        }
        cursor = skip_ws(cursor);
        if bytes.get(cursor) != Some(&b'=') {
            continue;
        }
        cursor = skip_ws(cursor + 1);
        let Some(&quote) = bytes.get(cursor) else { break };
        if quote != b'"' && quote != b'\'' {
            break;
        }
        let quote_char = quote as char;
        let value_start = cursor + 1;
        let Some(end) = attributes.get(value_start..).and_then(|rest| rest.find(quote_char)) else {
            break;
        };
        parsed.push((name.to_string(), decode_entities(&attributes[value_start..value_start + end])));
        cursor = value_start + end + 1;
    }
    parsed
}

/// The model as the field list shows it: tables with their columns and data types, the measures with
/// their home table and number format, and the relationships.
fn model_json(model: &DataModel) -> Json {
    json!({
        "tables": model
            .tables
            .iter()
            .map(|table| {
                json!({
                    "name": table.name,
                    "columns": table
                        .columns
                        .iter()
                        .map(|column| json!({"name": column.name, "type": column.data_type}))
                        .collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>(),
        "measures": model
            .measures
            .iter()
            .map(|measure| json!({"name": measure.name, "table": measure.table, "format": measure.format}))
            .collect::<Vec<_>>(),
        "relationships": model
            .relationships
            .iter()
            .map(|relationship| {
                json!({
                    "from_table": relationship.from_table,
                    "from_column": relationship.from_column,
                    "to_table": relationship.to_table,
                    "to_column": relationship.to_column,
                })
            })
            .collect::<Vec<_>>(),
    })
}

/// One model PivotTable's settings as the pane shows them: the axes as `Table[Column]` references,
/// the filters with their allowed values (a blank as JSON `null`), the value measures, the layout
/// and the three totals flags.
fn selected_json(model: &DataModel, part: &ModelPivotPartInfo, formulas: &BTreeMap<String, String>) -> Json {
    let spec = &part.spec;
    json!({
        "name": spec.name,
        "sheet": part.sheet,
        "at": part.location.a1(),
        // The grouping source (`createPivot`'s `measure`), distinct from the Σ Values measures:
        // a session measure's name, or `""` when grouping comes from the first Values entry's
        // table (a summarized column's generated implicit measure, or a legacy report without one).
        "measure": spec
            .source
            .as_deref()
            .filter(|source| model.measure_index(source).is_some())
            .unwrap_or(""),
        "row_fields": spec.row_fields.iter().map(field_text).collect::<Vec<_>>(),
        "column_fields": spec.column_fields.iter().map(field_text).collect::<Vec<_>>(),
        "filters": spec
            .filters
            .iter()
            .map(|filter| {
                let field = field_text(&filter.field);
                // `(All)` is the field with no `allowed` key, the shape `createPivot` reads back as
                // a filter that keeps every value.
                if filter.all {
                    return json!({"field": field});
                }
                let lookup = numeric_lookup(model, &filter.field);
                let mut allowed: Vec<Json> = filter.allowed.iter().map(|value| pivot_scalar_json_recovered(&lookup, value)).collect();
                // The reader reports blank as a flag on the filter; the pane lists it as a member
                // like any other, which is the shape `createPivot` accepts back.
                if filter.include_blank {
                    allowed.push(Json::Null);
                }
                json!({"field": field, "allowed": allowed})
            })
            .collect::<Vec<_>>(),
        "values": spec.values.iter().map(|value| value_json(model, spec, value, formulas)).collect::<Vec<_>>(),
        "layout": layout_name(spec.layout),
        "row_subtotals": spec.row_subtotals,
        "column_subtotals": spec.column_subtotals,
        "grand_totals": spec.grand_totals,
    })
}

/// One Σ Values entry as the pane (and `createPivot.values`) takes it back.
///
/// A measure the session model declares is its name. A column put in Σ Values becomes an implicit
/// measure that lives only in the pivot cache; reporting it as `{column, aggregate}` is what lets
/// the field list re-apply the pivot, because the session model has no measure to name.
fn value_json(model: &DataModel, spec: &ModelPivotSpec, value: &ModelPivotValue, formulas: &BTreeMap<String, String>) -> Json {
    if model.measure_index(&value.measure).is_some() {
        return Json::String(value.measure.clone());
    }
    let Some((aggregate_name, rest)) = value.measure.split_once(" of ") else {
        return Json::String(value.measure.clone());
    };
    let Some(aggregate) = Aggregate::parse(aggregate_name) else {
        return Json::String(value.measure.clone());
    };
    let table = spec
        .measures
        .iter()
        .find(|measure| measure.name.eq_ignore_ascii_case(&value.measure))
        .and_then(|measure| model.tables.iter().find(|table| table.name.eq_ignore_ascii_case(&measure.table)));
    let Some(table) = table else { return Json::String(value.measure.clone()) };
    // The stored formula names the summarized column exactly: the pivot cache's extension
    // metadata, or the model database (`xl/model/item.data`) as a fallback. Without one the
    // caption is only a hint: a suffix makes it ambiguous when a column with that suffixed name
    // exists too.
    let column = match formulas.get(&value.measure.to_ascii_lowercase()) {
        Some(formula) => column_from_formula(table, aggregate, formula),
        None => column_from_caption(table, rest),
    };
    let Some(column) = column else {
        return Json::String(value.measure.clone());
    };
    json!({"column": format!("{}{}", gridcraft_dax::table_ref(&table.name), gridcraft_dax::column_ref(&column.name)), "aggregate": aggregate.label()})
}

/// The column whose implicit measure formula matches `formula` (`SUM(Sales[Amount])`).
fn column_from_formula<'a>(table: &'a gridcraft_dax::model::ModelTable, aggregate: Aggregate, formula: &str) -> Option<&'a ModelColumn> {
    let target = normalize_formula(formula);
    table.columns.iter().find(|column| aggregate.formula(&table.name, &column.name).is_some_and(|expected| normalize_formula(&expected) == target))
}

/// A canonical token-stream key for formula identity: whitespace is irrelevant, identifiers and
/// function names fold to lowercase, string literals stay exact, and token boundaries are kept so
/// `1 - -2` and `1--2` (a comment) remain different formulas.
fn normalize_formula(text: &str) -> String {
    let trimmed = text.trim().trim_start_matches('=').trim();
    let Ok(tokens) = gridcraft_dax::tokenize(trimmed) else {
        return trimmed.to_string();
    };
    let mut out = String::with_capacity(trimmed.len());
    for token in &tokens {
        let part = match &token.kind {
            gridcraft_dax::TokenKind::Eof => continue,
            gridcraft_dax::TokenKind::Ident(name) | gridcraft_dax::TokenKind::QuotedIdent(name) => {
                format!("id:{:?}", name.to_ascii_lowercase())
            }
            gridcraft_dax::TokenKind::BracketIdent(name) => format!("br:{:?}", name.to_ascii_lowercase()),
            gridcraft_dax::TokenKind::String(value) => format!("str:{value:?}"),
            other => format!("{other:?}"),
        };
        out.push_str(&part);
        out.push('\u{0}');
    }
    out
}

/// The column an implicit measure's caption names (`Sum of Amount2`), when exactly one column fits.
///
/// `implicit_measure` appends one numeric suffix (2, 3, …) when the name is taken, so try the exact
/// column first and then every split that leaves such a suffix — shortest suffix first. When more
/// than one distinct column fits, the caption alone cannot say which one was summarized: answer
/// `None` rather than guess.
fn column_from_caption<'a>(table: &'a gridcraft_dax::model::ModelTable, rest: &str) -> Option<&'a ModelColumn> {
    let mut candidates = vec![rest.to_string()];
    let digits = rest.len() - rest.trim_end_matches(|character: char| character.is_ascii_digit()).len();
    for cut in 1..=digits {
        let (column, suffix) = rest.split_at(rest.len() - cut);
        if !suffix.starts_with('0') && suffix.parse::<u32>().is_ok_and(|number| number >= 2) {
            candidates.push(column.to_string());
        }
    }
    let mut found: Option<&ModelColumn> = None;
    for candidate in &candidates {
        let Some(column) = table.columns.iter().find(|column| column.name.eq_ignore_ascii_case(candidate)) else { continue };
        if let Some(first) = found
            && !std::ptr::eq(first, column)
        {
            return None;
        }
        found = Some(column);
    }
    found
}

/// A field reference as the DAX text `pivot_fields` reads back: `Table[Column]`, quoted when the
/// table name is reserved or punctuated, with `]` escaped in the column name.
fn field_text(field: &ModelPivotFieldRef) -> String {
    format!("{}{}", gridcraft_dax::table_ref(&field.table), gridcraft_dax::column_ref(&field.column))
}

/// A layout as the command's own `compact|outline|tabular` spelling.
fn layout_name(layout: ModelPivotLayout) -> &'static str {
    match layout {
        ModelPivotLayout::Compact => "compact",
        ModelPivotLayout::Outline => "outline",
        ModelPivotLayout::Tabular => "tabular",
    }
}

/// A cache scalar as JSON: numbers as numbers, text as text, blank as `null`. A non-finite number
/// has no JSON form and reads as `null`.
fn pivot_scalar_json(value: &ModelPivotScalar) -> Json {
    match value {
        ModelPivotScalar::Blank => Json::Null,
        ModelPivotScalar::Number(number) => serde_json::Number::from_f64(*number).map(Json::Number).unwrap_or(Json::Null),
        ModelPivotScalar::Text(text) => Json::String(text.clone()),
        ModelPivotScalar::Boolean(flag) => Json::Bool(*flag),
    }
}

/// A cached number recovered to its unambiguous model Integer when the cache rounded it (Int64
/// values above 2^53 share an f64); otherwise the plain cache JSON.
fn pivot_scalar_json_recovered(lookup: &BTreeMap<u64, Option<Scalar>>, value: &ModelPivotScalar) -> Json {
    if let ModelPivotScalar::Number(number) = value
        && let Some(Scalar::Integer(integer)) = lookup.get(&number.to_bits()).and_then(|slot| slot.as_ref())
    {
        return json!(integer);
    }
    pivot_scalar_json(value)
}

// ---------------------------------------------------------------- parameters

fn wrong_type(key: &str, what: &str) -> EngineError {
    bad(CMD, format!("`{key}` must be {what}"))
}

/// An optional string parameter: absent and JSON `null` both mean "none"; anything else is an
/// error, so a mistyped parameter never silently takes the default.
fn optional_str<'a>(p: &'a Json, key: &str) -> Result<Option<&'a str>> {
    match p.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s.trim())),
        Some(_) => Err(wrong_type(key, "a string")),
    }
}

/// An optional boolean parameter, strict about its type.
fn optional_bool(p: &Json, key: &str) -> Result<Option<bool>> {
    match p.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(wrong_type(key, "true or false")),
    }
}

/// A field list: an array of `Table[Column]` references (a single string is accepted too).
fn field_list(p: &Json, key: &str) -> Result<Vec<String>> {
    match p.get(key) {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::String(s)) => Ok(vec![s.clone()]),
        Some(Json::Array(items)) => {
            if items.len() > MAX_AXIS_FIELDS {
                return Err(bad(CMD, format!("`{key}` accepts at most {MAX_AXIS_FIELDS} fields")));
            }
            items.iter().map(|item| item.as_str().map(str::to_string).ok_or_else(|| wrong_type(key, "a list of field names"))).collect()
        }
        Some(_) => Err(wrong_type(key, "a list of field names")),
    }
}

/// One aggregation Excel offers for a column in the values area, and the DAX an implicit measure
/// over that column evaluates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aggregate {
    Sum,
    Average,
    Count,
    Min,
    Max,
}

impl Aggregate {
    /// The five aggregates, in the order Excel's Summarize Values By menu lists them.
    const ALL: [Aggregate; 5] = [Aggregate::Sum, Aggregate::Average, Aggregate::Count, Aggregate::Min, Aggregate::Max];

    /// The aggregate's canonical name (`Sum`): the prefix of an implicit measure's name and the
    /// spelling a `values` entry accepts, case-insensitively.
    fn label(self) -> &'static str {
        match self {
            Aggregate::Sum => "Sum",
            Aggregate::Average => "Average",
            Aggregate::Count => "Count",
            Aggregate::Min => "Min",
            Aggregate::Max => "Max",
        }
    }

    /// The aggregate `name` spells; `None` for anything else.
    fn parse(name: &str) -> Option<Aggregate> {
        Aggregate::ALL.into_iter().find(|aggregate| name.trim().eq_ignore_ascii_case(aggregate.label()))
    }

    /// Whether the aggregate needs a numeric column. `Count` counts a column's non-blank values,
    /// so it takes any type.
    fn needs_number(self) -> bool {
        !matches!(self, Aggregate::Count)
    }

    /// The formula Excel's implicit measure for `table[column]` evaluates, spelled by the same
    /// builder the model window uses. `Count` is `COUNT` and not `COUNTROWS`: Excel counts the
    /// column's non-blank values.
    fn formula(self, table: &str, column: &str) -> Option<String> {
        gridcraft_dax::implicit_measure_formula(self.label(), table, column)
    }
}

/// The aggregate a column gets when its `values` entry names none: numbers sum, everything else
/// counts — Excel's default summarization.
fn default_aggregate(column: &ModelColumn) -> Aggregate {
    if matches!(data_type(column.data_type.as_deref()), ModelPivotDataType::Number) { Aggregate::Sum } else { Aggregate::Count }
}

/// One entry of the values area as the caller wrote it: a measure name, or a model column and the
/// aggregation that summarizes it.
enum ValueEntry {
    Measure(String),
    Column { field: String, aggregate: Option<String> },
}

/// The values area resolved against the model: the value fields in column order, and the implicit
/// measures the `{column, aggregate}` entries declare.
struct ValuesArea {
    /// The measure names [`PivotTable::values`] holds.
    names: Vec<String>,
    /// Measures over model columns, made for this call only (see [`create`]).
    implicit: Vec<Measure>,
}

/// The optional `values` area, in column order: measure names and `{column, aggregate}` objects (a
/// single string is accepted too). Absent, `null` or empty keeps the single measure the pivot is
/// built around.
fn values_param(p: &Json) -> Result<Vec<ValueEntry>> {
    match p.get("values") {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::String(measure)) => Ok(vec![ValueEntry::Measure(measure.clone())]),
        Some(Json::Array(items)) => {
            if items.len() > MAX_VALUE_FIELDS {
                return Err(bad(CMD, format!("`values` accepts at most {MAX_VALUE_FIELDS} fields")));
            }
            items.iter().map(value_entry).collect()
        }
        Some(_) => Err(wrong_type("values", "a list of measure names or {column, aggregate} objects")),
    }
}

/// Whether `values` holds a `{column, aggregate}` entry — the only kind that makes an implicit
/// measure, and so the only kind that needs the measure names the kept PivotTables declare. A
/// malformed `values` answers `false` and is left for [`values_param`] to refuse.
fn has_column_value(p: &Json) -> bool {
    p.get("values").and_then(Json::as_array).is_some_and(|items| items.iter().any(Json::is_object))
}

/// One `values` entry: a measure name, or `{column, aggregate?}`.
fn value_entry(item: &Json) -> Result<ValueEntry> {
    if let Some(measure) = item.as_str() {
        return Ok(ValueEntry::Measure(measure.to_string()));
    }
    let object = item.as_object().ok_or_else(|| wrong_type("values", "a list of measure names or {column, aggregate} objects"))?;
    let field = object
        .get("column")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .ok_or_else(|| bad(CMD, "a `values` entry needs `column` (`Table[Column]`) or a measure name"))?;
    let aggregate = match object.get("aggregate") {
        None | Some(Json::Null) => None,
        Some(Json::String(name)) => Some(name.clone()),
        Some(_) => return Err(wrong_type("aggregate", "a summarization name (Sum, Average, Count, Min or Max)")),
    };
    Ok(ValueEntry::Column { field: field.to_string(), aggregate })
}

/// The values area resolved against `model`: every measure name in the model's spelling, and one
/// implicit measure per `{column, aggregate}` entry, named the way Excel names it (`Sum of
/// Amount`) and made unique in the model.
///
/// The column is checked before anything renders: it must exist, and `Sum`, `Average`, `Min` and
/// `Max` need a numeric column (`Count` takes any type).
fn values_area(model: &DataModel, p: &Json, kept: &[(String, Option<String>)]) -> Result<ValuesArea> {
    let entries = values_param(p)?;
    let mut names: Vec<String> = Vec::with_capacity(entries.len());
    let mut implicit: Vec<Measure> = Vec::new();
    for entry in entries {
        match entry {
            ValueEntry::Measure(name) => names.push(resolve_measure(model, &name)?),
            ValueEntry::Column { field, aggregate } => {
                let measure = implicit_measure(model, &field, aggregate.as_deref(), &implicit, kept)?;
                names.push(measure.name.clone());
                implicit.push(measure);
            }
        }
    }
    Ok(ValuesArea { names, implicit })
}

/// The implicit measure a `{column, aggregate}` value is.
///
/// The name is Excel's `Sum of Amount`, with a number appended when the model, an earlier value of
/// the same call, or a measure a kept PivotTable declares under that name for a different formula
/// already carries it; two pivots share an implicit caption only when their formulas say the same
/// thing, so one never silently overwrites the other in `xl/model/item.data`. The formula is the one
/// Excel's implicit measure evaluates, parsed here because [`gridcraft_dax::Evaluator`] takes only
/// prepared measures.
fn implicit_measure(
    model: &DataModel,
    field: &str,
    aggregate: Option<&str>,
    taken: &[Measure],
    kept: &[(String, Option<String>)],
) -> Result<Measure> {
    let reference = field_ref(model, field)?;
    let column = model
        .tables
        .iter()
        .find(|table| table.name.eq_ignore_ascii_case(&reference.table))
        .and_then(|table| table.columns.iter().find(|column| column.name.eq_ignore_ascii_case(&reference.column)))
        .ok_or_else(|| bad(CMD, format!("`{field}` is not a model column")))?;
    let aggregate = match aggregate {
        Some(name) => Aggregate::parse(name)
            .ok_or_else(|| bad(CMD, format!("unknown summarization `{name}` for `{field}` (Sum, Average, Count, Min or Max)")))?,
        None => default_aggregate(column),
    };
    if aggregate.needs_number() && !matches!(data_type(column.data_type.as_deref()), ModelPivotDataType::Number) {
        return Err(bad(CMD, format!("`{field}` is not a numeric column, so {} can't summarize it; use Count instead", aggregate.label())));
    }
    let formula = aggregate
        .formula(&reference.table, &reference.column)
        .ok_or_else(|| other(format!("the implicit measure for `{field}` could not be built")))?;
    let target = normalize_formula(&formula);
    let base = format!("{} of {}", aggregate.label(), reference.column);
    let mut name = base.clone();
    let mut suffix = 1u32;
    // Pigeonhole bound: at most this many names can already be occupied across the model, the
    // earlier values of this call and the kept PivotTables, so the next candidate must be free.
    let occupied = model.measures.len().saturating_add(taken.len()).saturating_add(kept.len());
    let limit = u32::try_from(occupied).unwrap_or(u32::MAX).saturating_add(1);
    while model.measure_index(&name).is_some()
        || taken.iter().any(|measure| measure.name.eq_ignore_ascii_case(&name))
        || kept.iter().any(|(kept_name, kept_formula)| {
            kept_name.eq_ignore_ascii_case(&name)
                && !kept_formula.as_deref().is_some_and(|formula| normalize_formula(formula.trim().trim_start_matches('=')) == target)
        })
    {
        suffix = suffix.saturating_add(1);
        if suffix > limit {
            return Err(other(format!("too many values over `{field}`")));
        }
        name = format!("{base}{suffix}");
    }
    let expr = parse_expression(&formula).map_err(|error| other(format!("the implicit measure for `{field}` could not be built: {error}")))?;
    Ok(Measure { name, formula, table: Some(reference.table), format: None, expr: Some(expr) })
}

/// A filter value as a DAX scalar; JSON `null` is BLANK.
fn filter_scalar(value: &Json) -> Result<Scalar> {
    Ok(match value {
        Json::Null => Scalar::Blank,
        Json::Bool(b) => Scalar::Boolean(*b),
        Json::String(s) => Scalar::String(s.clone()),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Scalar::Integer(i),
            None => Scalar::Decimal(n.as_f64().ok_or_else(|| wrong_type("filters", "a list of values"))?),
        },
        Json::Object(map) => {
            if let Some(scaled) = map.get("$currency").and_then(Json::as_i64) {
                Scalar::Currency(scaled)
            } else if let Some(serial) = map.get("$dateTime").and_then(Json::as_f64) {
                Scalar::DateTime(serial)
            } else {
                return Err(wrong_type("filters", "a list of values"));
            }
        }
        _ => return Err(wrong_type("filters", "a list of values")),
    })
}

/// The `filters` parameter: `[{field, allowed: [..], include_blank?}]`.
///
/// An absent `allowed` key is Excel's `(All)`: the field becomes a page field that keeps every
/// value (`PivotFilter::all`). An `allowed` list that is present, even empty, is an exact member
/// set — an empty one keeps nothing, as in `gridcraft_dax::PivotFilter` — so the two cases stay
/// distinguishable.
fn filters_param(p: &Json) -> Result<Vec<PivotFilter>> {
    let items = match p.get("filters") {
        None | Some(Json::Null) => return Ok(Vec::new()),
        Some(Json::Array(items)) => items,
        Some(_) => return Err(wrong_type("filters", "a list of {field, allowed} objects")),
    };
    if items.len() > MAX_FILTERS {
        return Err(bad(CMD, format!("a PivotTable can have at most {MAX_FILTERS} filters")));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let field = item
            .get("field")
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|field| !field.is_empty())
            .ok_or_else(|| bad(CMD, "a filter needs `field`"))?;
        let requested = item.get("allowed").or_else(|| item.get("values"));
        // JSON `null` means absent, as it does for every other parameter: the field is a page
        // field that keeps every value.
        let all = matches!(requested, None | Some(Json::Null));
        let mut allowed = match requested {
            None | Some(Json::Null) => Vec::new(),
            Some(Json::Array(values)) => {
                // This bounds the members of one page filter, not the number of fields on an axis:
                // a pivot read back from a file can select more than an axis may hold.
                if values.len() > MAX_AXIS_MEMBERS {
                    return Err(bad(CMD, format!("a filter accepts at most {MAX_AXIS_MEMBERS} values")));
                }
                values.iter().map(filter_scalar).collect::<Result<Vec<_>>>()?
            }
            Some(_) => return Err(wrong_type("filters", "a list of {field, allowed} objects")),
        };
        let include_blank = match item.get("include_blank") {
            None | Some(Json::Null) => false,
            Some(Json::Bool(b)) => *b,
            Some(_) => return Err(wrong_type("include_blank", "true or false")),
        };
        if include_blank && !allowed.iter().any(|value| matches!(value, Scalar::Blank)) {
            allowed.push(Scalar::Blank);
        }
        // An empty selection has no persisted form: the cache writer rejects a page field with no
        // member, no blank and no `(All)`, which would fail after the report was staged. Checked
        // after the blank, because `allowed: [], include_blank: true` selects the blank alone, and
        // skipped for `(All)` (`allowed: null`), whose empty list means every value.
        if allowed.is_empty() && !all {
            return Err(bad(CMD, "`allowed` selects no value: leave it out for the filter's (All)"));
        }
        // The blank counts toward the limit the readback enforces, or a pivot created here would
        // be refused by its own Apply.
        if allowed.len() > MAX_AXIS_MEMBERS {
            return Err(bad(CMD, format!("a filter accepts at most {MAX_AXIS_MEMBERS} values")));
        }
        out.push(PivotFilter { field: field.to_string(), allowed, all });
    }
    Ok(out)
}

fn layout_param(p: &Json) -> Result<PivotLayout> {
    Ok(match optional_str(p, "layout")? {
        None | Some("") => PivotLayout::Compact,
        Some(name) => match name.to_ascii_lowercase().as_str() {
            "compact" => PivotLayout::Compact,
            "outline" => PivotLayout::Outline,
            "tabular" => PivotLayout::Tabular,
            _ => return Err(bad(CMD, format!("unknown layout `{name}` (compact, outline or tabular)"))),
        },
    })
}

/// A measure name resolved to the model's own spelling; an unknown name is a parameter error.
fn resolve_measure(model: &DataModel, name: &str) -> Result<String> {
    model
        .measure_index(name)
        .and_then(|index| model.measures.get(index))
        .map(|measure| measure.name.clone())
        .ok_or_else(|| bad(CMD, format!("no measure named `{name}` in the data model")))
}

/// The pivot the parameters describe, with every value field resolved by [`values_area`] and every
/// other name resolved against the model, so an unknown measure, table or field is an error before
/// anything is rendered.
fn pivot_param(model: &DataModel, p: &Json, values: &[String], retained_source: Option<&str>) -> Result<PivotTable> {
    // The source measure supplies the grouping table. `measure` is optional when the values area
    // names one: a pivot built from a column alone groups by that column's table, exactly as the
    // implicit measure it declared says. Replacing an existing report without `measure` keeps its
    // stored grouping source instead of inferring one from the first value.
    let measure = match optional_str(p, "measure")?.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => resolve_measure(model, name)?,
        None => match retained_source {
            Some(source) => resolve_measure(model, source)?,
            None => values.first().cloned().ok_or_else(|| bad(CMD, "a PivotTable needs `measure` or a column in `values`"))?,
        },
    };
    let row_fields = field_list(p, "row_fields")?;
    let column_fields = field_list(p, "column_fields")?;
    // Resolving now reports an unknown field as a parameter error, and proves every field belongs
    // to a model table before the renderer and the cache writer see it.
    for field in row_fields.iter().chain(&column_fields) {
        pivot_fields(model, std::slice::from_ref(field)).map_err(|error| bad(CMD, error.to_string()))?;
    }
    let filters = filters_param(p)?;
    let mut pivot = PivotTable::new(optional_str(p, "name")?.unwrap_or_default(), measure);
    pivot.values = values.to_vec();
    pivot.row_fields = row_fields;
    pivot.column_fields = column_fields;
    pivot.filters = filters;
    pivot.layout = layout_param(p)?;
    pivot.row_subtotals = optional_bool(p, "row_subtotals")?.unwrap_or(false);
    pivot.column_subtotals = optional_bool(p, "column_subtotals")?.unwrap_or(false);
    pivot.grand_totals = optional_bool(p, "grand_totals")?.unwrap_or(false);
    Ok(pivot)
}

/// The destination sheet (default: the active one) and the pivot's top-left cell (default: A3).
fn destination(s: &Session, p: &Json) -> Result<(String, CellRef)> {
    let d = s.doc()?;
    let sheet = match optional_str(p, "sheet")? {
        Some(name) if !name.is_empty() => {
            let index = d.wb.sheet_index(name).ok_or_else(|| bad(CMD, format!("no sheet named `{name}`")))?;
            d.wb.sheet(index).map(|sheet| sheet.name.clone()).unwrap_or_default()
        }
        _ => d.wb.active().map(|sheet| sheet.name.clone()).ok_or(EngineError::NoDocument)?,
    };
    let at = match optional_str(p, "at")? {
        None | Some("") => CellRef::new(2, 0),
        Some(text) => {
            let (named, body) = super::split_sheet(text);
            if let Some(named) = named
                && !named.eq_ignore_ascii_case(&sheet)
            {
                return Err(bad(CMD, format!("`{text}` names a sheet other than `{sheet}`")));
            }
            RangeRef::parse(body).map(|range| range.start).ok_or_else(|| bad(CMD, format!("not a cell: `{text}`")))?
        }
    };
    Ok((sheet, at))
}

/// The workbook's `xl/model/item.data` with the session model's measures written into it, when a
/// read kept the part: the cache can then be refreshed in Excel and its measures evaluate.
///
/// Measures live only in the session model, so a cache that references them needs them in the
/// workbook's model too; `write_measures` rewrites the `MdxScript` of the kept container without
/// touching its tables.
fn model_data(s: &mut Session, measure_count: usize, replacing: Option<&str>) -> Result<Option<Arc<[u8]>>> {
    let (doc_uid, bytes, kept_pivots) = {
        let Ok(d) = s.doc() else { return Ok(None) };
        let Some(preserved) = d.wb.preserved.as_ref() else { return Ok(None) };
        let Some(part) = preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case(MODEL_DATA_PART)) else {
            return Ok(None);
        };
        let (parts, _) = gridcraft_xlsx::read_kept_model_pivots(&d.wb).unwrap_or_default();
        (d.uid, Arc::clone(&part.data), parts)
    };
    let generated = generated_implicit_measures(s, &kept_pivots);
    let Some(model) = s.dax_model.as_ref() else { return Ok(Some(bytes)) };
    let mut measures: Vec<gridcraft_dax::model_file::ModelMeasure> = model
        .measures
        .iter()
        .filter_map(|measure| {
            let table = measure.table.clone()?;
            let formula = measure.formula.trim().trim_start_matches('=').trim().to_string();
            (!table.trim().is_empty() && !formula.is_empty()).then(|| gridcraft_dax::model_file::ModelMeasure {
                table,
                name: measure.name.clone(),
                formula,
                format: measure.format.clone().unwrap_or_default(),
            })
        })
        .collect();
    if measures.is_empty() {
        return Ok(Some(bytes));
    }
    // The writer replaces the cube's MDX script without touching its tables, so a session model
    // over other tables would drop the embedded model's measures while leaving its tables behind.
    // Only a model bound to the workbook's embedded model may rewrite those measures.
    let embedded = gridcraft_dax::model_file::read_model(&bytes)
        .map_err(|error| other(format!("the workbook's embedded data model could not be read: {error}")))?;
    let tables_match = model_matches_embedded(model, &embedded);
    let already_bound = s.dax_model_binding == Some(doc_uid);
    let identifies = already_bound || measures_identify_embedded(model, measure_count, &embedded, &generated);
    if !tables_match {
        return Err(other(
            "the loaded data model does not match the workbook's embedded model's tables, columns and data, so its measures cannot be rewritten; load the workbook's own model before creating a PivotTable",
        ));
    }
    if !relationships_match(model, &embedded.relationships) {
        return Err(other(
            "the loaded data model's relationships do not match the workbook's embedded model, and relationship changes cannot be written to the workbook; reload the workbook's own model before creating a PivotTable",
        ));
    }
    if !identifies {
        return Err(other(
            "the loaded data model's measures do not match the workbook's embedded model, so it is not bound to this workbook and its measures cannot be rewritten; load the workbook's own model before creating a PivotTable",
        ));
    }
    if !already_bound {
        s.dax_model_binding = Some(doc_uid);
    }
    let current = embedded.measures;
    // A rewritten script replaces every measure, so keep the ones the workbook's kept model
    // PivotTables still reference (an implicit measure written by an earlier call lives only in
    // the cache). A session measure of the same name wins.
    let referenced: std::collections::BTreeSet<String> = kept_pivots
        .iter()
        .filter(|part| replacing.is_none_or(|name| !part.spec.name.eq_ignore_ascii_case(name)))
        .flat_map(|part| part.spec.values.iter().map(|value| value.measure.clone()))
        .collect();
    for name in referenced {
        if measures.iter().any(|measure| measure.name.eq_ignore_ascii_case(&name)) {
            continue;
        }
        if let Some(existing) = current.iter().find(|measure| measure.name.eq_ignore_ascii_case(&name)) {
            measures.push(existing.clone());
        }
    }
    let written = gridcraft_dax::model_file::write_measures(&bytes, &measures)
        .map_err(|error| other(format!("the data model could not be written to the workbook: {error}")))?;
    Ok(Some(Arc::from(written)))
}

/// Binds the loaded session model to the active workbook when the workbook's embedded model has
/// the same visible tables, columns, row data and measures. `dataModel.load` calls this after
/// clearing any earlier binding; a model loaded before its workbook opened binds on first use in
/// [`model_data`]. An unrelated model that merely shares rows stays unbound and may not rewrite the
/// embedded measures.
pub(crate) fn bind_model_to_workbook(s: &mut Session) {
    s.dax_model_binding = None;
    let Ok(d) = s.doc() else { return };
    let doc_uid = d.uid;
    let bound = {
        let Some(model) = s.dax_model.as_ref() else { return };
        let Some(preserved) = d.wb.preserved.as_ref() else { return };
        let Some(part) = preserved.parts.iter().find(|part| part.name.eq_ignore_ascii_case(MODEL_DATA_PART)) else { return };
        let Ok(embedded) = gridcraft_dax::model_file::read_model(&part.data) else { return };
        let (parts, _) = gridcraft_xlsx::read_kept_model_pivots(&d.wb).unwrap_or_default();
        let generated = generated_implicit_measures(s, &parts);
        let count = model.measures.len();
        model_matches_embedded(model, &embedded) && measures_identify_embedded(model, count, &embedded, &generated)
    };
    if bound {
        s.dax_model_binding = Some(doc_uid);
    }
}

/// Whether the session model's own measures (the first `measure_count`, before implicit value
/// measures are appended for the call) are exactly the workbook's embedded measures: every name,
/// table and DAX formula matches. This is the initial identity proof for
/// [`Session::dax_model_binding`]; once bound, later measure edits are the changes being written.
fn measures_identify_embedded(
    model: &DataModel,
    measure_count: usize,
    embedded: &gridcraft_dax::model_file::ModelData,
    generated: &BTreeMap<String, (String, String)>,
) -> bool {
    let session = model.measures.get(..measure_count.min(model.measures.len())).unwrap_or(&model.measures);
    let session_has = |name: &str| session.iter().any(|measure| measure.name.trim().eq_ignore_ascii_case(name));
    let formula = |text: &str| normalize_formula(text.trim().trim_start_matches('='));
    let embedded_measures: Vec<_> = embedded
        .measures
        .iter()
        .filter(|measure| {
            let Some((table, generated_formula)) = generated.get(&measure.name.to_ascii_lowercase()) else {
                return true;
            };
            session_has(&measure.name)
                || !(measure.table.trim().eq_ignore_ascii_case(table.trim()) && formula(&measure.formula) == formula(generated_formula))
        })
        .collect();
    if session.len() != embedded_measures.len() {
        return false;
    }
    session.iter().all(|measure| {
        let Some(embedded) = embedded_measures.iter().find(|candidate| candidate.name.eq_ignore_ascii_case(measure.name.trim())) else {
            return false;
        };
        embedded.table.trim().eq_ignore_ascii_case(measure.table.as_deref().unwrap_or("").trim())
            && formula(&measure.formula) == formula(&embedded.formula)
    })
}

/// The implicit measures the pivot writer generated and saved in `item.data` but deliberately kept
/// out of the session model. A saved pivot's cache names them and stores their SUM/COUNT/… formula,
/// so a reload of the original JSON can still bind to the workbook by excluding exactly these
/// definitions from the measure-identity check.
fn generated_implicit_measures(s: &Session, parts: &[ModelPivotPartInfo]) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for part in parts {
        let marked = read_generated_measures(s, &part.spec.name);
        if marked.is_empty() {
            continue;
        }
        let formulas = measure_formulas(s, &part.spec.name);
        for name in marked {
            let Some(measure) = part.spec.measures.iter().find(|measure| measure.name.eq_ignore_ascii_case(&name)) else {
                continue;
            };
            let Some(formula) = formulas.get(&name.to_ascii_lowercase()) else {
                continue;
            };
            out.insert(name, (measure.table.clone(), formula.clone()));
        }
    }
    out
}

/// Whether the session model has the workbook's embedded tables, columns and row data.
///
/// Hidden internal tables of the embedded model (Excel's `Metrics`) are not part of the user's
/// model. Matching names alone is not identity — two unrelated models can share a schema while
/// their data differs — so the row values must match too. Measures are checked separately by
/// [`measures_identify_embedded`] when establishing [`Session::dax_model_binding`]; after that
/// binding, the session model's measures are the edits being written.
fn relationships_match(model: &DataModel, embedded: &[gridcraft_dax::model_file::ModelRelationship]) -> bool {
    if model.relationships.len() != embedded.len() {
        return false;
    }
    model.relationships.iter().all(|relationship| {
        embedded.iter().any(|candidate| {
            relationship.from_table.eq_ignore_ascii_case(&candidate.foreign_table)
                && relationship.from_column.eq_ignore_ascii_case(&candidate.foreign_column)
                && relationship.to_table.eq_ignore_ascii_case(&candidate.primary_table)
                && relationship.to_column.eq_ignore_ascii_case(&candidate.primary_column)
                && (!relationship.inactive) == candidate.active
        })
    })
}

fn model_matches_embedded(model: &DataModel, embedded: &gridcraft_dax::model_file::ModelData) -> bool {
    let mut embedded_tables: BTreeMap<String, &gridcraft_dax::model_file::ModelTableData> =
        embedded.tables.iter().filter(|table| table.visible).map(|table| (table.name.to_ascii_lowercase(), table)).collect();
    if embedded_tables.len() != model.tables.len() {
        return false;
    }
    model.tables.iter().all(|table| {
        let Some(embedded) = embedded_tables.remove(&table.name.to_ascii_lowercase()) else {
            return false;
        };
        if embedded.columns.len() != table.columns.len() {
            return false;
        }
        let session_columns: BTreeMap<String, usize> =
            table.columns.iter().enumerate().map(|(index, column)| (column.name.to_ascii_lowercase(), index)).collect();
        embedded.columns.iter().all(|embedded_column| {
            let Some(&index) = session_columns.get(&embedded_column.name.to_ascii_lowercase()) else {
                return false;
            };
            if embedded_column.values.len() != table.rows.len() {
                return false;
            }
            table.rows.iter().enumerate().all(|(row, values)| {
                // DAX reads a model row that ends before the column as blank.
                let session = values.get(index).unwrap_or(&Scalar::Blank);
                same_scalar(session, &embedded_column.values[row])
            })
        })
    })
}

/// Whether two model scalars hold the same value; numeric variants compare by value so a JSON
/// number and a stored column value agree.
fn same_scalar(left: &Scalar, right: &Scalar) -> bool {
    match (left, right) {
        (Scalar::Blank, Scalar::Blank) => true,
        (Scalar::Boolean(left), Scalar::Boolean(right)) => left == right,
        (Scalar::String(left), Scalar::String(right)) => left == right,
        // Integers are exact: converting two Int64 values to f64 first would merge values above
        // 2^53 (9007199254740992 and 9007199254740993).
        (Scalar::Integer(left), Scalar::Integer(right)) => left == right,
        (Scalar::Currency(left), Scalar::Currency(right)) => left == right,
        (Scalar::DateTime(left), Scalar::DateTime(right)) => left == right,
        (Scalar::Decimal(left), Scalar::Decimal(right)) => left == right,
        (Scalar::Integer(integer), Scalar::Decimal(decimal)) | (Scalar::Decimal(decimal), Scalar::Integer(integer)) => {
            decimal_is_exact_integer(*decimal, *integer)
        }
        _ => match (scalar_number(left), scalar_number(right)) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        },
    }
}

/// Whether `decimal` is exactly the integer `integer`: finite, integral, in `i64` range and
/// losslessly castable. `decimal as i64` saturates, so the range check comes first.
fn decimal_is_exact_integer(decimal: f64, integer: i64) -> bool {
    decimal.is_finite() && decimal.fract() == 0.0 && decimal >= i64::MIN as f64 && decimal < 9_223_372_036_854_775_808.0 && decimal as i64 == integer
}

/// A numeric model scalar as a number for comparing two representations of the same value.
fn scalar_number(value: &Scalar) -> Option<f64> {
    match value {
        Scalar::Integer(value) => Some(*value as f64),
        Scalar::Decimal(value) => Some(*value),
        Scalar::Currency(value) => Some(*value as f64 / 10_000.0),
        Scalar::DateTime(value) => Some(*value),
        _ => None,
    }
}

/// The PivotTable's name: the `name` parameter (checked against every PivotTable the workbook
/// already has) or the first free `ModelPivotN`.
///
/// `replace` re-applies a PivotTable the workbook keeps under that name — the field-list pane's
/// Apply — and [`gridcraft_xlsx::attach_model_pivot`] updates that pivot in place. A PivotTable the
/// writer cannot rewrite (a worksheet pivot) keeps its name reserved either way.
fn pivot_name(wb: &Workbook, requested: Option<&str>, replace: bool) -> Result<String> {
    let kept = kept_pivot_names(wb);
    let kept_name = |name: &str| kept.iter().any(|kept| kept.eq_ignore_ascii_case(name));
    let taken = |name: &str| wb.sheets.iter().any(|sheet| sheet.pivots.iter().any(|pivot| pivot.name.eq_ignore_ascii_case(name))) || kept_name(name);
    match requested.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => {
            if taken(name) && !(replace && kept_name(name)) {
                return Err(other("A PivotTable with that name already exists."));
            }
            Ok(name.to_string())
        }
        None => Ok((1..).map(|n| format!("ModelPivot{n}")).find(|name| !taken(name)).unwrap_or_default()),
    }
}

/// The names of the PivotTables the workbook keeps in its preserved parts — the model PivotTables
/// this command made before, whose names the model does not hold.
fn kept_pivot_names(wb: &Workbook) -> Vec<String> {
    all_preserved_parts(wb)
        .into_iter()
        .filter(|part| is_pivot_table_part(&part.name))
        .filter_map(|part| std::str::from_utf8(&part.data).ok())
        .filter_map(|xml| attribute_value(xml, "name=\""))
        .collect()
}

/// The `cacheId` of the new cache: past every PivotTable id and every cache the workbook already
/// keeps, so a second model PivotTable gets a cache of its own.
fn next_cache_id(wb: &Workbook) -> u32 {
    let mut max = wb.sheets.iter().flat_map(|sheet| sheet.pivots.iter().map(|pivot| pivot.id)).max().unwrap_or(0);
    if let Some(preserved) = &wb.preserved {
        for part in &preserved.parts {
            if let Some(id) = part_number(&part.name, "xl/pivotcache/pivotcachedefinition", ".xml") {
                max = max.max(id);
            }
        }
        for element in preserved.elements.iter().filter(|element| element.slot == "pivotCaches" || element.slot == "pivotCache") {
            for id in numbers_after(&element.xml, "cacheId=\"") {
                max = max.max(id);
            }
        }
    }
    wb.next_object_id().max(max.saturating_add(1))
}

/// The `N` of `<dir>/<stem>N<ext>`, matched case-insensitively.
fn part_number(name: &str, prefix: &str, suffix: &str) -> Option<u32> {
    name.to_ascii_lowercase().strip_prefix(prefix)?.strip_suffix(suffix)?.parse().ok()
}

/// Every number that follows `marker` in `xml` (`cacheId="` gives the declared cache ids).
fn numbers_after(xml: &str, marker: &str) -> Vec<u32> {
    xml.match_indices(marker)
        .filter_map(|(at, _)| {
            let rest = xml.get(at.saturating_add(marker.len())..)?;
            rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
        })
        .collect()
}

// ---------------------------------------------------------------- report

/// The rendered pivot as worksheet values: the header row, then one row per rendered row.
fn report_grid(table: &gridcraft_dax::TableValue) -> Result<Vec<Vec<CoreValue>>> {
    let width = table.columns.len();
    let cells = table.rows.len().saturating_mul(width).saturating_add(width);
    if cells > MAX_REPORT_CELLS {
        return Err(other(format!("The PivotTable report is too large for the sheet: {cells} cells (the limit is {MAX_REPORT_CELLS}).")));
    }
    let mut grid = Vec::with_capacity(table.rows.len() + 1);
    grid.push(table.columns.iter().map(|column| CoreValue::text(column.name.as_str())).collect());
    for row in &table.rows {
        let mut cells = Vec::with_capacity(width);
        for column in 0..width {
            cells.push(row.get(column).map(scalar_value).unwrap_or(CoreValue::Empty));
        }
        grid.push(cells);
    }
    Ok(grid)
}

/// A DAX scalar as a worksheet value: numbers and dates as numbers, text as text, BLANK as an
/// empty cell.
fn scalar_value(value: &Scalar) -> CoreValue {
    match value {
        Scalar::Blank => CoreValue::Empty,
        Scalar::Boolean(value) => CoreValue::Bool(*value),
        Scalar::Integer(value) => CoreValue::Number(*value as f64),
        Scalar::Currency(value) => CoreValue::Number(*value as f64 / 10_000.0),
        Scalar::Decimal(value) => CoreValue::Number(*value),
        Scalar::DateTime(value) => CoreValue::Number(*value),
        Scalar::String(value) => CoreValue::text(value.as_str()),
    }
}

/// Whether a report body and its page rows fit the report budget creation enforces.
///
/// `report_grid` bounds only the body rectangle; page rows add one cell per non-empty page entry and
/// must not make a report creation accepted look like an oversized foreign rectangle.
fn report_within_budget(body: RangeRef, pages: &[Vec<String>]) -> bool {
    let rows = u64::from(body.end.row.saturating_sub(body.start.row)).saturating_add(1);
    let cols = u64::from(body.end.col.saturating_sub(body.start.col)).saturating_add(1);
    let body_cells = rows.saturating_mul(cols);
    let page_cells: u64 = pages.iter().map(|row| row.iter().filter(|text| !text.is_empty()).count() as u64).sum();
    body_cells <= MAX_REPORT_CELLS as u64 && page_cells <= MAX_REPORT_CELLS as u64
}

/// The page-field rows above the report body: one caption row and one selected-item row per
/// filter, as Excel lays them out.
fn page_rows_for(spec: &ModelPivotSpec) -> Vec<Vec<String>> {
    let mut rows = Vec::with_capacity(spec.filters.len() * PAGE_ROWS);
    for filter in &spec.filters {
        rows.push(vec![filter.field.column.clone()]);
        rows.push(vec![page_item(filter)]);
    }
    rows
}

/// The item a page field shows: its only allowed value, `(All)`, `(Multiple Items)`, or
/// `(No Items)` for an explicitly empty list — an exact empty member set, which keeps no rows.
fn page_item(filter: &ModelPivotFilter) -> String {
    if filter.all {
        return "(All)".to_string();
    }
    // The cache stores a blank member as `include_blank`, not in `allowed`; count it so the old
    // caption reconstructs exactly what the writer drew (`(Blank)`, not `(No Items)`).
    let members = filter.allowed.len().saturating_add(usize::from(filter.include_blank));
    match members {
        0 => "(No Items)".to_string(),
        1 => filter.allowed.first().map(|value| value.label()).unwrap_or_else(|| ModelPivotScalar::Blank.label()),
        _ => "(Multiple Items)".to_string(),
    }
}

/// One number format per value field, in values order; `None` where the measure has no format.
fn value_formats(values: &[ModelPivotValue]) -> Vec<Option<String>> {
    values.iter().map(|value| value.number_format.clone().filter(|format| !format.trim().is_empty())).collect()
}

/// Interns one style per value field that has a format; the workbook's style table is shared, so
/// this runs before the sheet is touched.
fn intern_formats(wb: &mut Workbook, formats: &[Option<String>]) -> Vec<Option<StyleId>> {
    let base = wb.styles.get(StyleId::default()).clone();
    formats
        .iter()
        .map(|format| {
            format.as_ref().map(|format| {
                let mut style = base.clone();
                style.num_fmt = NumFmt::new(format);
                wb.styles.intern(style)
            })
        })
        .collect()
}

/// The number of label columns the layout writes before the value columns.
fn label_column_count(layout: ModelPivotLayout, row_fields: usize) -> usize {
    match layout {
        ModelPivotLayout::Compact => 1,
        ModelPivotLayout::Outline | ModelPivotLayout::Tabular => row_fields,
    }
}

/// Gives the value columns of the report their measure's number format, so the cells read the way
/// Excel's would. The report repeats the value fields once per column group, so the formats cycle;
/// the header row and the label columns keep the sheet's style.
fn apply_formats(sheet: &mut gridcraft_model::Sheet, body: CellRef, rows: usize, width: usize, label_columns: usize, formats: &[Option<StyleId>]) {
    if formats.is_empty() || width <= label_columns {
        return;
    }
    for row in 1..rows {
        for col in label_columns..width {
            let Some(id) = formats.get((col - label_columns) % formats.len()).copied().flatten() else { continue };
            sheet.set_style(CellRef::new(body.row.saturating_add(row as u32), body.col.saturating_add(col as u32)), id);
        }
    }
}

// ---------------------------------------------------------------- conversion

/// The data type a model column declares, as the cache metadata describes it.
fn data_type(name: Option<&str>) -> ModelPivotDataType {
    match name.map(str::trim) {
        None | Some("") | Some("String") | Some("Text") => ModelPivotDataType::Text,
        Some("Int64" | "Double" | "Decimal" | "Currency") => ModelPivotDataType::Number,
        Some("DateTime" | "Date") => ModelPivotDataType::Date,
        Some("Boolean") => ModelPivotDataType::Boolean,
        Some(_) => ModelPivotDataType::Unknown,
    }
}

/// A model column as the cache declares it; the caption is the name.
fn spec_column(column: &ModelColumn) -> ModelPivotColumn {
    ModelPivotColumn { name: column.name.clone(), caption: column.name.clone(), data_type: data_type(column.data_type.as_deref()) }
}

/// A `Table[Column]` reference resolved to the model's own spelling.
fn field_ref(model: &DataModel, field: &str) -> Result<ModelPivotFieldRef> {
    let resolved = pivot_fields(model, std::slice::from_ref(&field.to_string())).map_err(|error| bad(CMD, error.to_string()))?;
    let first = resolved.first().ok_or_else(|| bad(CMD, format!("`{field}` is not a model column")))?;
    let table = model.tables.get(first.table).ok_or_else(|| bad(CMD, format!("no table named `{field}`")))?;
    let column = table.columns.get(first.column).ok_or_else(|| bad(CMD, format!("no column named `{field}`")))?;
    Ok(ModelPivotFieldRef { table: table.name.clone(), column: column.name.clone() })
}

/// The values area: the pivot's measures with their captions and formats.
fn spec_values(model: &DataModel, pivot: &PivotTable) -> Result<Vec<ModelPivotValue>> {
    let mut out = Vec::new();
    for measure in pivot.value_measures() {
        let index = model.measure_index(&measure).ok_or_else(|| bad(CMD, format!("no measure named `{measure}` in the data model")))?;
        let measure = model.measures.get(index).ok_or_else(|| bad(CMD, format!("no measure named `{measure}` in the data model")))?;
        out.push(ModelPivotValue {
            measure: measure.name.clone(),
            caption: measure.name.clone(),
            number_format: measure.format.clone().filter(|format| !format.trim().is_empty()),
        });
    }
    Ok(out)
}

/// A field cannot be on both axes: the cache writer rejects it, and Excel has no such PivotTable.
fn check_axes(spec: &ModelPivotSpec) -> Result<()> {
    for field in &spec.row_fields {
        if spec.column_fields.contains(field) {
            return Err(bad(CMD, format!("`{}[{}]` can't be on both the row and column axes", field.table, field.column)));
        }
    }
    Ok(())
}

/// Most members one axis field may contribute to the cache's shared items.
const MAX_AXIS_MEMBERS: usize = 10_000;

/// The distinct values of one axis field, in the renderer's ascending group order (BLANK first).
///
/// A field with more than [`MAX_AXIS_MEMBERS`] values contributes no member list: the writer then
/// omits its `<items>` rather than writing an unbounded cache, and Excel rebuilds them on refresh.
fn axis_members(model: &DataModel, fields: &[ModelPivotFieldRef]) -> Vec<Vec<ModelPivotScalar>> {
    let mut out = Vec::with_capacity(fields.len());
    for field in fields {
        let values = model
            .table_index(&field.table)
            .and_then(|table| model.column_index(table, &field.column).map(|column| (table, column)))
            .and_then(|(table, column)| model.tables.get(table).map(|table| (table, column)))
            .map(|(table, column)| {
                let mut seen: BTreeMap<gridcraft_dax::value::ScalarKey, Scalar> = BTreeMap::new();
                for row in &table.rows {
                    let value = row.get(column).cloned().unwrap_or(Scalar::Blank);
                    seen.entry(gridcraft_dax::value::ScalarKey::from(&value)).or_insert(value);
                    // A field with more members than an axis may hold contributes none: stop here
                    // rather than build the whole set only to discard it.
                    if seen.len() > MAX_AXIS_MEMBERS {
                        return Vec::new();
                    }
                }
                seen.into_values().collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if values.len() > MAX_AXIS_MEMBERS {
            out.push(Vec::new());
        } else {
            out.push(values.iter().map(model_scalar).collect());
        }
    }
    out
}

/// The whole model plus the pivot's fields, filters, values, layout and totals, as the cache and
/// PivotTable writers read them.
fn spec_from_model(model: &DataModel, pivot: &PivotTable, values: &[ModelPivotValue]) -> Result<ModelPivotSpec> {
    let tables = model
        .tables
        .iter()
        .map(|table| ModelPivotTable {
            name: table.name.clone(),
            // The engine has no worksheet connection per model table: the model comes from JSON,
            // not from a sheet table, so the declaration carries no connection name.
            connection: String::new(),
            columns: table.columns.iter().map(spec_column).collect(),
        })
        .collect();
    let relationships = model
        .relationships
        .iter()
        .map(|relationship| ModelPivotRelationship {
            from_table: relationship.from_table.clone(),
            from_column: relationship.from_column.clone(),
            to_table: relationship.to_table.clone(),
            to_column: relationship.to_column.clone(),
        })
        .collect();
    let measures = model
        .measures
        .iter()
        .map(|measure| ModelPivotMeasure {
            table: measure.table.clone().unwrap_or_default(),
            name: measure.name.clone(),
            formula: measure.formula.trim().trim_start_matches('=').to_string(),
            number_format: measure.format.clone().filter(|format| !format.trim().is_empty()),
        })
        .collect();
    let row_fields = pivot.row_fields.iter().map(|field| field_ref(model, field)).collect::<Result<Vec<_>>>()?;
    let column_fields = pivot.column_fields.iter().map(|field| field_ref(model, field)).collect::<Result<Vec<_>>>()?;
    let filters = pivot
        .filters
        .iter()
        .map(|filter| {
            let field = field_ref(model, &filter.field)?;
            let allowed = filter.allowed.iter().map(model_scalar).collect();
            let include_blank = filter.allowed.iter().any(|value| matches!(value, Scalar::Blank));
            Ok(ModelPivotFilter { field, allowed, include_blank, all: filter.all })
        })
        .collect::<Result<Vec<_>>>()?;
    let row_members = axis_members(model, &row_fields);
    let column_members = axis_members(model, &column_fields);
    Ok(ModelPivotSpec {
        name: pivot.name.clone(),
        // Filled in when the workbook is at hand.
        cache_id: 1,
        connection_id: 1,
        source: (!pivot.source.trim().is_empty()).then(|| pivot.source.clone()),
        tables,
        relationships,
        measures,
        row_fields,
        row_members,
        column_fields,
        column_members,
        filters,
        values: values.to_vec(),
        layout: match pivot.layout {
            PivotLayout::Compact => ModelPivotLayout::Compact,
            PivotLayout::Outline => ModelPivotLayout::Outline,
            PivotLayout::Tabular => ModelPivotLayout::Tabular,
        },
        row_subtotals: pivot.row_subtotals,
        column_subtotals: pivot.column_subtotals,
        // The renderer writes a group's subtotal after its leaves.
        subtotal_top: false,
        grand_totals: pivot.grand_totals,
        style: None,
    })
}

/// A DAX scalar as a cache shared item: currency un-scales to its value, a date stays its serial.
fn model_scalar(value: &Scalar) -> ModelPivotScalar {
    match value {
        Scalar::Blank => ModelPivotScalar::Blank,
        Scalar::Boolean(value) => ModelPivotScalar::Boolean(*value),
        Scalar::Integer(value) => ModelPivotScalar::Number(*value as f64),
        Scalar::Currency(value) => ModelPivotScalar::Number(*value as f64 / 10_000.0),
        Scalar::Decimal(value) => ModelPivotScalar::Number(*value),
        Scalar::DateTime(value) => ModelPivotScalar::Number(*value),
        Scalar::String(value) => ModelPivotScalar::Text(value.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(all: bool, allowed: Vec<ModelPivotScalar>) -> ModelPivotFilter {
        ModelPivotFilter { field: ModelPivotFieldRef { table: "Sales".into(), column: "Channel".into() }, allowed, include_blank: false, all }
    }

    #[test]
    fn an_implicit_measure_formula_identifies_its_column_over_an_ambiguous_caption() {
        let table = gridcraft_dax::model::ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Amount2".into(), data_type: Some("Double".into()) },
            ],
            rows: Vec::new(),
        };
        assert_eq!(
            column_from_formula(&table, Aggregate::Sum, "SUM(Sales[Amount])").map(|column| column.name.as_str()),
            Some("Amount"),
            "the stored formula names the column even when the caption ends in a column name"
        );
        assert_eq!(column_from_formula(&table, Aggregate::Sum, "SUM(Sales[Amount2])").map(|column| column.name.as_str()), Some("Amount2"));
        assert_eq!(column_from_formula(&table, Aggregate::Sum, "AVERAGE(Sales[Amount])"), None, "the aggregate must match the caption");
        // Without a formula, a caption that fits both `Amount2` and `Amount` cannot pick one.
        assert_eq!(column_from_caption(&table, "Amount2"), None, "an ambiguous caption is not guessed");
        assert_eq!(
            column_from_caption(&table, "Amount3").map(|column| column.name.as_str()),
            Some("Amount"),
            "only one column fits a suffixed caption"
        );
    }

    #[test]
    fn formula_comparison_keeps_whitespace_inside_identifiers() {
        let table = gridcraft_dax::model::ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Net Amount".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "NetAmount".into(), data_type: Some("Double".into()) },
            ],
            rows: Vec::new(),
        };
        assert_eq!(
            column_from_formula(&table, Aggregate::Sum, "SUM(Sales[NetAmount])").map(|column| column.name.as_str()),
            Some("NetAmount"),
            "a bracketed identifier keeps its whitespace, so `Net Amount` is a different column"
        );
        assert_eq!(
            column_from_formula(&table, Aggregate::Sum, "SUM( Sales[NetAmount] )").map(|column| column.name.as_str()),
            Some("NetAmount"),
            "harmless spacing outside identifiers does not matter"
        );
        assert_eq!(column_from_formula(&table, Aggregate::Sum, "SUM(Sales[Net Amount])").map(|column| column.name.as_str()), Some("Net Amount"));
    }

    #[test]
    fn formula_comparison_follows_the_models_ascii_case_rules() {
        // The model folds names with ASCII case rules only, so `İ` (U+0130) and `i` + U+0307 are
        // two columns; Unicode lowercasing would merge them and return the first column's formula.
        let table = gridcraft_dax::model::ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "\u{130}".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "i\u{307}".into(), data_type: Some("Double".into()) },
            ],
            rows: Vec::new(),
        };
        assert_eq!(column_from_formula(&table, Aggregate::Sum, "SUM(Sales[\u{130}])").map(|column| column.name.as_str()), Some("\u{130}"));
        assert_eq!(
            column_from_formula(&table, Aggregate::Sum, "SUM(Sales[i\u{307}])").map(|column| column.name.as_str()),
            Some("i\u{307}"),
            "the dotted-i column is not the U+0130 column"
        );
    }

    #[test]
    fn measure_formulas_round_trip_in_the_cache_extension() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><pivotCacheDefinition xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cacheFields count="2"><cacheField name="[Sales].[Region].[Region]" caption="Region" numFmtId="0" hierarchy="0" level="1"><sharedItems/></cacheField><cacheField name="[Measures].[Sum of Net &amp; Amount]" caption="Sum of Net &amp; Amount" numFmtId="0" hierarchy="1" level="32767"/></cacheFields><extLst><ext uri="{725AE2AE-9491-48be-B2B4-4EB974FC3084}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:pivotCacheDefinition supportSubqueryNonVisual="1" supportSubqueryCalcMem="1" supportAddCalcMems="1"/></ext></extLst></pivotCacheDefinition>"#;
        let measures = vec![("Sum of Net & Amount".to_string(), "SUM(Sales[Net & Amount])".to_string())];
        let rewritten = with_measure_formulas(xml, &measures).expect("the cache gains the extension");
        assert!(rewritten.contains(r#"<gc:measure name="Sum of Net &amp; Amount" formula="SUM(Sales[Net &amp; Amount])"/>"#), "{rewritten}");
        let fields_start = rewritten.find("<cacheFields").expect("cache fields");
        let fields_end = rewritten.find("</cacheFields>").expect("cache fields end");
        assert!(
            !rewritten[fields_start..fields_end].contains("formula="),
            "the OLAP cache field carries no formula attribute: {}",
            &rewritten[fields_start..fields_end]
        );
        let ext = rewritten.find(MEASURE_FORMULAS_EXT_URI).expect("extension present");
        let ext_lst_end = rewritten.find("</extLst>").expect("extension list present");
        assert!(ext < ext_lst_end, "the metadata lives inside the cache definition's extLst");
        let mut read = BTreeMap::new();
        collect_measure_formulas(&rewritten, &mut read);
        assert_eq!(read, BTreeMap::from([("sum of net & amount".to_string(), "SUM(Sales[Net & Amount])".to_string())]));
        assert_eq!(with_measure_formulas(&rewritten, &measures), None, "a second pass changes nothing");
        // A cache definition with no extension list gains one before its closing tag.
        let bare = r#"<pivotCacheDefinition><cacheFields count="0"></cacheFields></pivotCacheDefinition>"#;
        let with_list = with_measure_formulas(bare, &measures).expect("a cache without an extLst gains one");
        assert!(with_list.contains(&format!("<extLst><ext uri=\"{MEASURE_FORMULAS_EXT_URI}\"")), "{with_list}");
        assert!(with_list.ends_with("</extLst></pivotCacheDefinition>"), "{with_list}");
    }

    #[test]
    fn an_omitted_trailing_model_cell_is_blank_when_binding_the_embedded_model() {
        let model = DataModel {
            tables: vec![gridcraft_dax::model::ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::String("East".into())], vec![Scalar::String("West".into())]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let embedded = |amount: Vec<Scalar>| gridcraft_dax::model_file::ModelData {
            tables: vec![gridcraft_dax::model_file::ModelTableData {
                name: "Sales".into(),
                visible: true,
                columns: vec![
                    gridcraft_dax::model_file::ModelColumnData {
                        name: "Region".into(),
                        data_type: "String".into(),
                        values: vec![Scalar::String("East".into()), Scalar::String("West".into())],
                    },
                    gridcraft_dax::model_file::ModelColumnData { name: "Amount".into(), data_type: "Double".into(), values: amount },
                ],
            }],
            ..Default::default()
        };
        assert!(
            model_matches_embedded(&model, &embedded(vec![Scalar::Blank, Scalar::Blank])),
            "a row that ends early reads the missing column as blank, as DAX does"
        );
        assert!(
            !model_matches_embedded(&model, &embedded(vec![Scalar::Integer(10), Scalar::Blank])),
            "a missing model cell does not match nonblank embedded data"
        );
    }

    #[test]
    fn large_integers_bind_only_when_their_values_are_exact() {
        let model = DataModel {
            tables: vec![gridcraft_dax::model::ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(1_000_000_000)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let embedded = |amount: i64| gridcraft_dax::model_file::ModelData {
            tables: vec![gridcraft_dax::model_file::ModelTableData {
                name: "Sales".into(),
                visible: true,
                columns: vec![
                    gridcraft_dax::model_file::ModelColumnData {
                        name: "Region".into(),
                        data_type: "String".into(),
                        values: vec![Scalar::String("East".into())],
                    },
                    gridcraft_dax::model_file::ModelColumnData {
                        name: "Amount".into(),
                        data_type: "Double".into(),
                        values: vec![Scalar::Integer(amount)],
                    },
                ],
            }],
            ..Default::default()
        };
        assert!(model_matches_embedded(&model, &embedded(1_000_000_000)), "equal large integers match");
        assert!(!model_matches_embedded(&model, &embedded(1_000_000_001)), "large integers differing by one do not");
    }

    #[test]
    fn integers_beyond_f64_precision_compare_exactly_when_binding() {
        let model = |amount: i64| DataModel {
            tables: vec![gridcraft_dax::model::ModelTable {
                name: "Sales".into(),
                columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(amount)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let embedded = |amount: i64| gridcraft_dax::model_file::ModelData {
            tables: vec![gridcraft_dax::model_file::ModelTableData {
                name: "Sales".into(),
                visible: true,
                columns: vec![gridcraft_dax::model_file::ModelColumnData {
                    name: "Amount".into(),
                    data_type: "Int64".into(),
                    values: vec![Scalar::Integer(amount)],
                }],
            }],
            ..Default::default()
        };
        assert!(!model_matches_embedded(&model(9_007_199_254_740_993), &embedded(9_007_199_254_740_992)));
        assert!(!model_matches_embedded(&model(9_007_199_254_740_992), &embedded(9_007_199_254_740_993)));
        assert!(model_matches_embedded(&model(9_007_199_254_740_993), &embedded(9_007_199_254_740_993)));
    }

    #[test]
    fn measure_formula_identity_preserves_string_literal_case() {
        assert_ne!(normalize_formula(r#""US""#), normalize_formula(r#""us""#), "string literals are data, not names");
        assert_eq!(normalize_formula("SUM(Sales[Amount])"), normalize_formula("sum(sales[amount])"), "names stay case-insensitive");
    }

    #[test]
    fn a_session_model_is_bound_to_the_embedded_one_only_when_tables_columns_and_data_match() {
        let model = DataModel {
            tables: vec![gridcraft_dax::model::ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(10)], vec![Scalar::String("West".into()), Scalar::Integer(20)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let region = || vec![Scalar::String("East".into()), Scalar::String("West".into())];
        let amount = || vec![Scalar::Integer(10), Scalar::Integer(20)];
        let embedded = |table_name: &str, columns: Vec<(&str, Vec<Scalar>)>, hidden: bool| gridcraft_dax::model_file::ModelData {
            tables: vec![gridcraft_dax::model_file::ModelTableData {
                name: table_name.into(),
                visible: true,
                columns: columns
                    .into_iter()
                    .map(|(name, values)| gridcraft_dax::model_file::ModelColumnData { name: name.into(), data_type: "Double".into(), values })
                    .collect(),
            }]
            .into_iter()
            .chain(hidden.then(|| gridcraft_dax::model_file::ModelTableData {
                name: "Metrics".into(),
                visible: false,
                columns: vec![gridcraft_dax::model_file::ModelColumnData {
                    name: "Defect Qty".into(),
                    data_type: "Double".into(),
                    values: Vec::new(),
                }],
            }))
            .collect(),
            ..Default::default()
        };
        assert!(model_matches_embedded(&model, &embedded("Sales", vec![("Region", region()), ("Amount", amount())], false)));
        assert!(
            model_matches_embedded(&model, &embedded("Sales", vec![("Region", region()), ("Amount", amount())], true)),
            "hidden internal tables are not part of the user's model"
        );
        assert!(
            !model_matches_embedded(
                &model,
                &embedded("Sales", vec![("Region", region()), ("Amount", vec![Scalar::Integer(10), Scalar::Integer(21)])], false)
            ),
            "the same schema with other data is not a binding"
        );
        assert!(
            !model_matches_embedded(&model, &embedded("Returns", vec![("Region", region()), ("Amount", amount())], false)),
            "a renamed table is refused"
        );
        assert!(!model_matches_embedded(&model, &embedded("Sales", vec![("Region", region())], false)), "a missing column is refused");
        assert!(
            !model_matches_embedded(
                &model,
                &embedded("Sales", vec![("Region", region()), ("Amount", amount()), ("Extra", vec![Scalar::Integer(1), Scalar::Integer(2)])], false)
            ),
            "an extra column is refused"
        );
    }

    #[test]
    fn report_budget_counts_body_and_page_cells_separately() {
        let body = RangeRef::new(CellRef::new(4, 0), CellRef::new(1003, 999));
        let pages = vec![vec!["Channel".to_string()], vec!["Web".to_string()]];
        assert!(report_within_budget(body, &pages), "a 1,000-by-1,000 body creation accepts still fits with page rows");
        assert!(report_within_budget(body, &[]));
        let over = RangeRef::new(CellRef::new(4, 0), CellRef::new(1004, 999));
        assert!(!report_within_budget(over, &pages), "one row past the body budget is too large");
    }

    #[test]
    fn a_page_field_captions_all_and_an_empty_member_set_differently() {
        assert_eq!(page_item(&filter(true, Vec::new())), "(All)", "an absent allowed list keeps every value");
        assert_eq!(page_item(&filter(false, Vec::new())), "(No Items)", "an explicit empty list keeps nothing");
        assert_eq!(page_item(&filter(false, vec![ModelPivotScalar::Text("Web".into())])), "Web");
        assert_eq!(page_item(&filter(false, vec![ModelPivotScalar::Text("Web".into()), ModelPivotScalar::Text("Store".into())])), "(Multiple Items)");
        let mut blank = filter(false, Vec::new());
        blank.include_blank = true;
        assert_eq!(page_item(&blank), "(blank)", "a blank-only page field shows its blank member, not (No Items)");
        let mut with_blank = filter(false, vec![ModelPivotScalar::Text("Web".into())]);
        with_blank.include_blank = true;
        assert_eq!(page_item(&with_blank), "(Multiple Items)", "the blank counts as a second member");
    }

    #[test]
    fn pivot_cache_part_targets_resolve_relative_to_the_pivot_table() {
        assert_eq!(
            resolve_part_target("xl/pivotTables/pivotTable1.xml", "../pivotCache/pivotCacheDefinition1.xml"),
            "xl/pivotCache/pivotCacheDefinition1.xml"
        );
        assert_eq!(resolve_part_target("xl/pivotTables/pivotTable1.xml", "/xl/pivotCache/c.xml"), "xl/pivotCache/c.xml");
    }

    #[test]
    fn contradictory_stored_formula_does_not_fall_back_to_caption_inference() {
        let mut model = DataModel {
            tables: vec![gridcraft_dax::model::ModelTable {
                name: "Sales".into(),
                columns: vec![gridcraft_dax::model::ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
                rows: Vec::new(),
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("parses");
        let spec = ModelPivotSpec {
            name: "P".into(),
            cache_id: 1,
            connection_id: 1,
            source: None,
            tables: vec![ModelPivotTable { name: "Sales".into(), connection: String::new(), columns: Vec::new() }],
            relationships: Vec::new(),
            measures: vec![ModelPivotMeasure { table: "Sales".into(), name: "Sum of Amount".into(), formula: String::new(), number_format: None }],
            row_fields: Vec::new(),
            row_members: Vec::new(),
            column_fields: Vec::new(),
            column_members: Vec::new(),
            filters: Vec::new(),
            values: vec![ModelPivotValue { measure: "Sum of Amount".into(), caption: "Sum of Amount".into(), number_format: None }],
            layout: ModelPivotLayout::Tabular,
            row_subtotals: true,
            column_subtotals: true,
            subtotal_top: false,
            grand_totals: true,
            style: None,
        };
        let mut formulas = BTreeMap::new();
        formulas.insert("sum of amount".to_string(), "2 * SUM(Sales[Amount])".to_string());
        let value = value_json(&model, &spec, &spec.values[0], &formulas);
        assert_eq!(value, Json::String("Sum of Amount".into()), "a mismatch must keep the measure reference");
    }

    #[test]
    fn filter_scalars_accept_currency_and_datetime_tags() {
        assert_eq!(filter_scalar(&json!({"$currency": 1234})).expect("currency"), Scalar::Currency(1234));
        assert_eq!(filter_scalar(&json!({"$dateTime": 45292.0})).expect("date"), Scalar::DateTime(45292.0));
    }

    #[test]
    fn relationship_mismatch_is_detected() {
        let mut model = DataModel {
            tables: vec![
                gridcraft_dax::model::ModelTable {
                    name: "Sales".into(),
                    columns: vec![gridcraft_dax::model::ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                    rows: Vec::new(),
                },
                gridcraft_dax::model::ModelTable {
                    name: "Products".into(),
                    columns: vec![gridcraft_dax::model::ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                    rows: Vec::new(),
                },
            ],
            relationships: vec![gridcraft_dax::model::Relationship {
                from_table: "Sales".into(),
                from_column: "Key".into(),
                to_table: "Products".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("parses");
        assert!(!relationships_match(&model, &[]));
        let embedded = [gridcraft_dax::model_file::ModelRelationship {
            foreign_table: "Sales".into(),
            foreign_column: "Key".into(),
            primary_table: "Products".into(),
            primary_column: "Key".into(),
            active: true,
            multiplicity: gridcraft_dax::model_file::RelationshipMultiplicity::ManyToOne,
        }];
        assert!(relationships_match(&model, &embedded));
    }

    #[test]
    fn formula_identity_compares_tokens_not_whitespace() {
        assert_ne!(normalize_formula("1 - -2"), normalize_formula("1--2"), "subtraction and a comment differ");
        assert_eq!(normalize_formula("SUM( Sales[X] )"), normalize_formula("sum(Sales[x])"), "spacing and function case do not matter");
        assert_ne!(normalize_formula("\"US\""), normalize_formula("\"us\""), "string literals stay exact");
    }

    #[test]
    fn implicit_measure_names_are_not_capped_by_the_values_area() {
        let mut measures = Vec::new();
        for suffix in 1..=65 {
            let name = if suffix == 1 { "Sum of Amount".to_string() } else { format!("Sum of Amount{suffix}") };
            measures.push(gridcraft_dax::Measure { name, formula: "1".into(), table: Some("Sales".into()), format: None, expr: None });
        }
        let model = DataModel {
            tables: vec![gridcraft_dax::ModelTable {
                name: "Sales".into(),
                columns: vec![gridcraft_dax::ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
                rows: Vec::new(),
            }],
            relationships: Vec::new(),
            measures,
        };
        let measure = implicit_measure(&model, "Sales[Amount]", None, &[], &[]).expect("implicit measure");
        assert_eq!(measure.name, "Sum of Amount66");
    }

    #[test]
    fn a_retained_pivot_cache_takes_its_cache_id() {
        // The reader keeps each cache entry on its own, so the singular slot carries the id too.
        let mut wb = gridcraft_model::Workbook::new();
        wb.preserved = Some(std::sync::Arc::new(gridcraft_model::preserved::Preserved {
            elements: vec![gridcraft_model::preserved::PreservedXml {
                slot: "pivotCache".into(),
                xml: r#"<pivotCache cacheId="7" r:id="rId1"/>"#.into(),
            }],
            ..Default::default()
        }));
        assert!(next_cache_id(&wb) > 7, "the retained cache id must not be reused");
    }

    #[test]
    fn a_kept_location_reads_its_ref_whatever_the_attribute_order_and_quotes() {
        // `ref` is not the first attribute of `<location>`, which the `key="` search misses.
        let xml = r#"<pivotTableDefinition name="Mine"><location firstHeaderRow="1" ref="A3:C7" rowPageCount="1"/></pivotTableDefinition>"#;
        assert_eq!(element_attribute(xml, "location", "ref").as_deref(), Some("A3:C7"));
        assert_eq!(element_attribute(xml, "location", "firstHeaderRow").as_deref(), Some("1"));
        assert_eq!(element_attribute(r#"<location ref='A3:C7'/>"#, "location", "ref").as_deref(), Some("A3:C7"));
        assert_eq!(element_attribute(r#"<location ref="A3&amp;C7"/>"#, "location", "ref").as_deref(), Some("A3&C7"));
        // XML allows whitespace around the `=`: `ref = "A3:C7"` is the same attribute.
        assert_eq!(element_attribute(r#"<location sht="Sheet1" ref = "A3:C7"/>"#, "location", "ref").as_deref(), Some("A3:C7"));
        assert_eq!(element_attribute(r#"<location ref= 'A3:C7' />"#, "location", "ref").as_deref(), Some("A3:C7"));
        // A longer element name that begins the same way is another element, and an attribute whose
        // name merely ends with the key is another attribute.
        assert_eq!(element_attribute(r#"<locationX ref="A3"/>"#, "location", "ref"), None);
        assert_eq!(element_attribute(r#"<location xref="A3"/>"#, "location", "ref"), None);
        assert_eq!(element_attribute("<pivotTableDefinition/>", "location", "ref"), None);
    }
}
