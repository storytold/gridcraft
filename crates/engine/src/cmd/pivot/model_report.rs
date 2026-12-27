//! A model report with an optional many-to-one lookup. Materialize the result as ordinary cells, so it
//! survives a workbook round trip without suggesting a live connection.
use gridcraft_core::{MAX_COLS, MAX_ROWS, MAX_TEXT_CHARS, Value};
use gridcraft_dax::pivot_table::{PivotLayout, PivotTable};
use gridcraft_dax::{
    BinaryOp, Binder, BoundExpr, Call, DataModel, Evaluator, Expr, ExprKind, Literal, Measure, ModelColumn, ModelTable, Name, NameRef, Scalar, Span,
    column_ref, parse_expression, table_ref,
};
use serde::Deserialize;

use crate::cmd::{
    extra::{saved_queries, stamp},
    stash,
};

use super::{CellRef, EngineError, Json, RangeRef, Result, Session, Sheet, create, edit, json, other, pv};

#[derive(Clone, Deserialize)]
struct Definition {
    name: String,
    formula: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lookup {
    table: String,
    source: String,
    key: String,
    foreign_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    lookup: Option<Lookup>,
    table: Option<String>,
    #[serde(default)]
    calculated_columns: Vec<Definition>,
    measures: Vec<Definition>,
    #[serde(default)]
    rows: Vec<String>,
    #[serde(default)]
    columns: Vec<String>,
    grand_totals: Option<bool>,
    #[serde(default)]
    linked: bool,
    /// Build from a registered model table instead of `source`.
    model: Option<String>,
}

fn problem(e: impl std::fmt::Display) -> EngineError {
    other(format!("Model report: {e}"))
}

// The full language includes arbitrary table generators and nested scans. Keep
// row expressions scalar and allow only one level of iteration in measures.
fn check(expr: &Expr, measure: bool, model: &DataModel, refs: &mut Vec<usize>) -> Result<()> {
    match &expr.kind {
        ExprKind::Literal(_) => Ok(()),
        ExprKind::Name(_) => {
            if let BoundExpr::Measure(index) = Binder::new(model).bind_expression(expr).map_err(problem)? {
                // Bound the work of evaluating dependent measures, including indirect scans.
                if !measure || refs.len() >= 16 {
                    return Err(problem("Use at most 16 measure references per formula, outside aggregates."));
                }
                refs.push(index);
            }
            Ok(())
        }
        ExprKind::Binary { op: BinaryOp::Concat, .. } => Err(problem("Text concatenation is not supported in model reports.")),
        ExprKind::Unary { expr, .. } => check(expr, measure, model, refs),
        ExprKind::Binary { left, right, .. } => {
            check(left, measure, model, refs)?;
            check(right, measure, model, refs)
        }
        ExprKind::Call(call) => {
            let scalar = match call.name.text.to_ascii_uppercase().as_str() {
                "FILTER" => {
                    if let Some(table) = call.args.first() {
                        if !matches!(&table.kind, ExprKind::Name(_) | ExprKind::Call(_)) {
                            return Err(problem("FILTER needs a table."));
                        }
                        check(table, false, model, refs)?;
                    }
                    return call.args.iter().skip(1).try_for_each(|arg| check(arg, false, model, refs));
                }
                "CALCULATE" if measure => true,
                "ALL" | "REMOVEFILTERS" | "RELATED" | "IF" | "DIVIDE" | "ABS" | "ROUND" | "BLANK" | "ISBLANK" | "COALESCE" => true,
                "SUM" | "MIN" | "MAX" | "AVERAGE" | "COUNT" | "COUNTA" | "COUNTROWS" | "DISTINCTCOUNT" | "SUMX" | "AVERAGEX" if measure => false,
                _ => return Err(problem(format!("{} is not supported in this expression.", call.name.text))),
            };
            call.args.iter().try_for_each(|arg| check(arg, measure && scalar, model, refs))
        }
        _ => Err(problem("Only scalar expressions and simple aggregate measures are supported.")),
    }
}

// There are no external slicers in these snapshots. In a CALCULATE modifier
// ALLSELECTED therefore clears the report grouping on the named columns, or
// every table for its argument-free form.
fn selection_modifiers(expr: &mut Expr, tables: &[ModelTable]) -> Result<()> {
    match &mut expr.kind {
        ExprKind::Unary { expr, .. } => selection_modifiers(expr, tables)?,
        ExprKind::Binary { left, right, .. } => {
            selection_modifiers(left, tables)?;
            selection_modifiers(right, tables)?;
        }
        ExprKind::Call(call) => {
            let mut clear_all = false;
            for (i, arg) in call.args.iter_mut().enumerate() {
                if i > 0
                    && call.name.text.eq_ignore_ascii_case("CALCULATE")
                    && let ExprKind::Call(modifier) = &mut arg.kind
                    && modifier.name.text.eq_ignore_ascii_case("ALLSELECTED")
                {
                    modifier.name = Name::bare("ALL");
                    if modifier.args.is_empty() {
                        let first = tables.first().ok_or_else(|| problem("Missing source."))?;
                        modifier.args.push(table_expr(&first.name));
                        clear_all = true;
                    }
                }
                selection_modifiers(arg, tables)?;
            }
            if clear_all {
                for table in tables.iter().skip(1) {
                    call.args.push(Expr::new(ExprKind::Call(Call { name: Name::bare("ALL"), args: vec![table_expr(&table.name)] }), Span::empty()));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn table_expr(name: &str) -> Expr {
    Expr::new(ExprKind::Name(NameRef::unqualified(Name::quoted(name))), Span::empty())
}

fn check_dependencies(edges: &[Vec<usize>], index: usize, depth: usize, budget: &mut usize) -> Result<()> {
    if depth > 8 || *budget == 0 {
        return Err(problem("Measure references are cyclic or too complex."));
    }
    *budget -= 1;
    for &next in edges.get(index).ok_or_else(|| problem("Missing measure."))? {
        check_dependencies(edges, next, depth + 1, budget)?;
    }
    Ok(())
}

fn calculated_column(model: &mut DataModel, def: Definition) -> Result<()> {
    let table = model.tables.first().ok_or_else(|| problem("Missing source."))?;
    if model.column_index(0, &def.name).is_some() {
        return Err(problem(format!("Duplicate column '{}'.", def.name)));
    }
    let expr = parse_expression(&def.formula).map_err(problem)?;
    check(&expr, false, model, &mut Vec::new())?;
    // Construct the call from the parsed expression, never by splicing user
    // input into a formula. Each column can reference earlier columns.
    let span = Span::empty();
    let source = table_expr(&table.name);
    let args = vec![source, Expr::literal(Literal::String(def.name.clone()), span), expr];
    let call = Expr::new(ExprKind::Call(Call { name: Name::bare("ADDCOLUMNS"), args }), span);
    let bound = Binder::new(model).bind_expression(&call).map_err(problem)?;
    let result = Evaluator::new(model).map_err(problem)?.evaluate_table(&bound).map_err(problem)?;
    let table = model.tables.first_mut().ok_or_else(|| problem("Missing source."))?;
    table.columns.push(ModelColumn { name: def.name, data_type: None });
    table.rows = result.rows;
    Ok(())
}

fn scalar(v: Value) -> Result<Scalar> {
    Ok(match v {
        Value::Empty => Scalar::Blank,
        Value::Number(n) => Scalar::Decimal(n),
        Value::Bool(b) => Scalar::Boolean(b),
        Value::Text(t) => Scalar::String(t.to_string()),
        _ => return Err(problem("Resolve source errors and arrays before creating a report.")),
    })
}

fn cell(v: Scalar) -> Result<Value> {
    Ok(match v {
        Scalar::Blank => Value::Empty,
        Scalar::Boolean(b) => Value::Bool(b),
        Scalar::Decimal(n) | Scalar::DateTime(n) => Value::number(n),
        Scalar::Integer(n) => Value::number(n as f64),
        Scalar::Currency(n) => Value::number(n as f64 / 10000.0),
        Scalar::String(t) if t.chars().count() <= MAX_TEXT_CHARS => Value::text(t),
        Scalar::String(_) => return Err(problem("A result is too long for a cell.")),
    })
}

fn read_table(wb: &super::Workbook, source: &str, name: String) -> Result<ModelTable> {
    let src = pv::read_source(wb, source, wb.active_sheet()).map_err(other)?;
    let columns = src.headers.into_iter().map(|name| ModelColumn { name, data_type: None }).collect();
    let rows = src.rows.into_iter().map(|row| row.into_iter().map(scalar).collect()).collect::<Result<Vec<_>>>()?;
    Ok(ModelTable { name, columns, rows })
}

fn render(s: &Session, report: &Report, source: &str) -> Result<(Vec<Scalar>, Vec<Vec<Scalar>>)> {
    let wb = &s.doc()?.wb;
    let (_, range) = pv::resolve_source(wb, source, wb.active_sheet()).map_err(other)?;
    if range.count() > 250_000 || u64::from(range.height()) * (u64::from(range.width()) + report.calculated_columns.len() as u64) > 500_000 {
        return Err(problem("Use at most 250,000 source cells and 500,000 cells including calculated columns."));
    }
    if report.measures.is_empty() || report.measures.len() > 64 || report.calculated_columns.len() > 8 || report.rows.len() + report.columns.len() > 8
    {
        return Err(problem("Choose 1–64 measures, up to 8 calculated columns and up to 8 grouping fields."));
    }
    let name = report.table.clone().or_else(|| report.model.clone()).unwrap_or_else(|| "Data".into());
    if name.trim().is_empty()
        || name.len() > 255
        || report.measures.iter().chain(&report.calculated_columns).any(|d| d.name.trim().is_empty() || d.name.len() > 255 || d.formula.len() > 1024)
    {
        return Err(problem("Supply names of 1–255 bytes and formulas of at most 1024 bytes."));
    }
    let table = read_table(wb, source, name.clone())?;
    let mut model = DataModel { tables: vec![table], ..Default::default() };
    if let Some(lookup) = &report.lookup {
        let (_, range) = pv::resolve_source(wb, &lookup.source, wb.active_sheet()).map_err(other)?;
        if range.count() > 250_000 || lookup.table.trim().is_empty() || lookup.table.len() > 255 {
            return Err(problem("Use a named lookup table with at most 250,000 cells."));
        }
        model.tables.push(read_table(wb, &lookup.source, lookup.table.clone())?);
        model.relationships.push(gridcraft_dax::Relationship {
            from_table: name.clone(),
            from_column: lookup.foreign_key.clone(),
            to_table: lookup.table.clone(),
            to_column: lookup.key.clone(),
            inactive: false,
            bidirectional: false,
        });
        model.parse_formulas().map_err(problem)?;
        let integrity = gridcraft_dax::validate_model(&model);
        if integrity.relationships.iter().any(|r| r.duplicate_to_keys > 0 || r.blank_to_keys > 0 || r.orphan_keys > 0 || r.blank_from_keys > 0) {
            return Err(problem("Lookup keys must be unique and nonblank. Every source key must match a lookup row."));
        }
    }
    let scan_limit = 100_000.min(50_000_000 / model.tables.iter().map(|t| t.rows.len()).sum::<usize>().max(1));
    for def in &report.calculated_columns {
        calculated_column(&mut model, def.clone())?;
    }
    for def in &report.measures {
        model.measures.push(Measure { name: def.name.clone(), formula: def.formula.clone(), table: Some(name.clone()), format: None, expr: None });
    }
    model.parse_formulas().map_err(problem)?;
    for measure in &mut model.measures {
        selection_modifiers(measure.expr.as_mut().ok_or_else(|| problem("Missing measure expression."))?, &model.tables)?;
    }
    let mut edges = Vec::new();
    for measure in &model.measures {
        let mut refs = Vec::new();
        check(measure.expr.as_ref().ok_or_else(|| problem("Missing measure expression."))?, true, &model, &mut refs)?;
        edges.push(refs);
    }
    for index in 0..edges.len() {
        check_dependencies(&edges, index, 0, &mut 128)?;
    }
    let fields = |fields: Vec<String>| {
        fields
            .into_iter()
            .map(|f| {
                if f.contains('[') && f.ends_with(']') && model.column_index(0, &f).is_none() {
                    f
                } else {
                    format!("{}{}", table_ref(&name), column_ref(&f))
                }
            })
            .collect()
    };
    let first = model.measures.first().ok_or_else(|| problem("A measure is required."))?;
    let result = PivotTable::new("Report", &first.name)
        .with_values(model.measures.iter().map(|m| m.name.clone()).collect())
        .with_row_fields(fields(report.rows.clone()))
        .with_column_fields(fields(report.columns.clone()))
        .with_layout(PivotLayout::Tabular)
        .with_grand_totals(report.grand_totals.unwrap_or(true))
        .with_max_cells(scan_limit)
        .render(&model)
        .map_err(problem)?;
    let height = result.rows.len() + 1;
    let width = result.columns.len();
    if width == 0 || width > MAX_COLS as usize || height > MAX_ROWS as usize {
        return Err(problem("The report does not fit on a sheet."));
    }
    let headers = result.columns.into_iter().map(|col| Scalar::String(col.name)).collect();
    Ok((headers, result.rows))
}

const KEY: &str = "file_model_reports";

fn definitions(wb: &super::Workbook) -> Result<Vec<Json>> {
    let Some(text) = stash::get(wb, KEY) else { return Ok(Vec::new()) };
    let saved: Vec<Json> = serde_json::from_str(&text).map_err(|_| problem("Cannot read this workbook's linked reports."))?;
    if saved.len() > 64 || saved.iter().any(|d| d["sheet"].as_str().is_none() || !d["params"].is_object()) {
        return Err(problem("Invalid linked report definitions."));
    }
    Ok(saved)
}

fn store(wb: &mut super::Workbook, definitions: &[Json]) -> Result<()> {
    if definitions.is_empty() {
        stash::remove(wb, KEY);
        return Ok(());
    }
    stash::set_json(wb, KEY, &json!(definitions))
}

const MODEL_KEY: &str = "file_data_model";

fn model_definitions(wb: &super::Workbook) -> Result<Vec<Json>> {
    let Some(text) = stash::get(wb, MODEL_KEY) else { return Ok(Vec::new()) };
    let saved: Vec<Json> = serde_json::from_str(&text).map_err(|_| problem("Cannot read this workbook's model tables."))?;
    if saved.len() > 64 || saved.iter().any(|d| d["name"].as_str().is_none() || d["source"].as_str().is_none()) {
        return Err(problem("Invalid model table definitions."));
    }
    Ok(saved)
}

fn store_model_definitions(wb: &mut super::Workbook, definitions: &[Json]) -> Result<()> {
    if definitions.is_empty() {
        stash::remove(wb, MODEL_KEY);
        return Ok(());
    }
    stash::set_json(wb, MODEL_KEY, &json!(definitions))
}

/// A query may grow or shrink. Only follow an explicitly linked query at
/// the original anchor; removing a connection leaves the imported cells.
fn query_source(wb: &super::Workbook, queries: &[Json], name: &str, original: &str) -> Option<String> {
    let q = queries.iter().find(|q| q["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))?;
    let (index, initial) = pv::resolve_source(wb, original, wb.active_sheet()).ok()?;
    let sheet = q["sheet"].as_str()?;
    let range = RangeRef::parse(q["range"].as_str()?)?;
    if wb.sheet_index(sheet)? != index || range.start != initial.start {
        return None;
    }
    Some(format!("'{}'!{}", sheet.replace('\'', "''"), range.a1()))
}

fn model_source(wb: &super::Workbook, model: &str) -> Result<String> {
    let table = model_definitions(wb)?
        .into_iter()
        .find(|d| d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(model)))
        .ok_or_else(|| problem(format!("No model table named '{model}'.")))?;
    let source = table["source"].as_str().ok_or_else(|| problem("Missing model table source."))?;
    if let Some(name) = table["query"].as_str() {
        let current = if table["queryRemoved"] == true { None } else { query_source(wb, &saved_queries(wb)?, name, source) };
        return current.ok_or_else(|| problem(format!("The linked query for '{model}' is missing or has moved.")));
    }
    Ok(source.to_owned())
}

/// The model tables registered in this workbook: named ranges a model report
/// can build from instead of typing a source range.
pub(super) fn model_list(s: &mut Session, _: &Json) -> Result<Json> {
    let wb = &s.doc()?.wb;
    let mut tables = model_definitions(wb)?;
    if tables.iter().any(|t| t["query"].is_string()) {
        let queries = saved_queries(wb)?;
        for table in &mut tables {
            if let (Some(name), Some(source)) = (table["query"].as_str(), table["source"].as_str()) {
                if let Some(current) = query_source(wb, &queries, name, source).filter(|_| table["queryRemoved"] != true) {
                    table["source"] = json!(current);
                } else {
                    table["missingQuery"] = json!(true);
                }
            }
        }
    }
    Ok(json!({"tables":tables}))
}

pub(super) fn model_add(s: &mut Session, p: &Json) -> Result<Json> {
    let name = crate::cmd::str_param(p, "name")
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 255 && !n.chars().any(char::is_control))
        .ok_or_else(|| problem("Enter a model table name up to 255 bytes."))?;
    let source = create::source_param(s, p)?;
    let wb = &s.doc()?.wb;
    let (sheet, range) = pv::resolve_source(wb, &source, wb.active_sheet()).map_err(other)?;
    let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    if range.height() < 1 || !sh.value(CellRef::new(range.start.row, range.start.col)).is_text() {
        return Err(problem("A model table needs a header row."));
    }
    crate::cmd::commit(s.doc_mut()?, |cx| {
        let mut saved = model_definitions(&cx.wb)?;
        // Registering again is how a table whose query was removed gets a new source.
        saved.retain(|d| d["queryRemoved"] != true || !d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
        if saved.iter().any(|d| d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))) {
            return Err(problem(format!("A model table named '{name}' already exists.")));
        }
        if saved.len() >= 64 {
            return Err(problem("This workbook already has 64 model tables."));
        }
        let mut definition = json!({"name": name, "source": source});
        if let Some(query) = p["query"].as_str().map(str::trim) {
            if !query.eq_ignore_ascii_case(name) || query_source(&cx.wb, &saved_queries(&cx.wb)?, query, &source).is_none() {
                return Err(problem("The model table must match the linked query destination."));
            }
            definition["query"] = json!(query);
        }
        saved.push(definition.clone());
        store_model_definitions(&mut cx.wb, &saved)?;
        Ok(definition)
    })
}

/// A model table never follows a later query that takes a removed one's name.
pub(in crate::cmd) fn query_removed(wb: &mut super::Workbook, name: &str) -> Result<()> {
    let Ok(mut saved) = model_definitions(wb) else { return Ok(()) };
    let mut changed = false;
    for table in saved.iter_mut().filter(|d| d["query"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))) {
        table["queryRemoved"] = json!(true);
        changed = true;
    }
    if changed { store_model_definitions(wb, &saved) } else { Ok(()) }
}

pub(super) fn model_remove(s: &mut Session, p: &Json) -> Result<Json> {
    let name = crate::cmd::str_param(p, "name").ok_or_else(|| problem("Enter a model table name."))?;
    crate::cmd::commit(s.doc_mut()?, |cx| {
        let mut saved = model_definitions(&cx.wb)?;
        let Some(i) = saved.iter().position(|d| d["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))) else {
            return Err(problem(format!("No model table named '{name}'.")));
        };
        saved.remove(i);
        store_model_definitions(&mut cx.wb, &saved)?;
        Ok(json!({"removed": name}))
    })
}

/// The sheets that Refresh All rebuilds: those with a pivot report or a linked model report.
pub(in crate::cmd) fn report_sheets(wb: &super::Workbook) -> Vec<String> {
    let pivots = wb.sheets.iter().filter(|sh| !sh.pivots.is_empty()).map(|sh| sh.name.clone());
    let linked = definitions(wb).unwrap_or_default();
    pivots.chain(linked.iter().filter_map(|d| d["sheet"].as_str().map(str::to_owned))).collect()
}

/// A renamed sheet keeps its linked reports, and the reports and model tables that read it.
pub(in crate::cmd) fn rename_sheet(wb: &mut super::Workbook, old: &str, new: &str) -> Result<()> {
    let follow = |source: Option<&mut Json>| {
        let Some(source) = source else { return false };
        let Some((Some(name), address)) = source.as_str().map(crate::cmd::split_sheet) else { return false };
        if !name.eq_ignore_ascii_case(old) {
            return false;
        }
        *source = json!(format!("'{}'!{address}", new.replace('\'', "''")));
        true
    };
    // Unreadable definitions stay as they are, and the commands that use them report it.
    if let Ok(mut saved) = definitions(wb) {
        let mut changed = false;
        for report in &mut saved {
            if report["sheet"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(old)) {
                report["sheet"] = json!(new);
                changed = true;
            }
            changed |= follow(report.pointer_mut("/params/source"));
            changed |= follow(report.pointer_mut("/params/lookup/source"));
        }
        if changed {
            store(wb, &saved)?;
        }
    }
    if let Ok(mut saved) = model_definitions(wb) {
        let mut changed = false;
        for table in &mut saved {
            changed |= follow(table.get_mut("source"));
        }
        if changed {
            store_model_definitions(wb, &saved)?;
        }
    }
    Ok(())
}

/// A deleted sheet takes its linked reports with it, so they can't write to a
/// later sheet of the same name.
pub(in crate::cmd) fn delete_sheet(wb: &mut super::Workbook, name: &str) -> Result<()> {
    let Ok(mut saved) = definitions(wb) else { return Ok(()) };
    let before = saved.len();
    saved.retain(|d| !d["sheet"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    if saved.len() < before { store(wb, &saved) } else { Ok(()) }
}

fn report_area(rows: u64, cols: u64) -> Result<RangeRef> {
    if rows == 0 || cols == 0 || rows > u64::from(MAX_ROWS) || cols > u64::from(MAX_COLS) || rows * cols > 500_000 {
        return Err(problem("Invalid linked report dimensions."));
    }
    Ok(RangeRef::new(CellRef::new(0, 0), CellRef::new(rows as u32 - 1, cols as u32 - 1)))
}

fn check_output(sheet: &Sheet, old: RangeRef, new: RangeRef) -> Result<String> {
    if sheet.is_protected() || sheet.visibility != gridcraft_model::Visibility::Visible {
        return Err(problem("The report sheet must be visible and unprotected."));
    }
    for area in [old, new] {
        if sheet.tables.iter().any(|t| t.range.intersects(&area))
            || sheet.pivots.iter().any(|p| p.last_range.is_some_and(|r| r.intersects(&area)))
            || sheet.merges.iter().chain(sheet.spill_ranges.values()).any(|r| r.intersects(&area))
            || sheet.cell_pictures.keys().any(|&c| area.contains(c))
            || sheet.cells.iter_range(area).any(|(c, cell)| cell.has_content() && !old.contains(c))
        {
            return Err(problem("Refreshing would overwrite other content on the report sheet."));
        }
    }
    stamp(sheet, old).map_err(|_| problem("The report contains a formula."))
}

pub(super) fn run(s: &mut Session, p: &Json) -> Result<Json> {
    let report = Report::deserialize(p).map_err(problem)?;
    let source = if let Some(model) = &report.model {
        if crate::cmd::str_param(p, "source").is_some_and(|t| !t.trim().is_empty()) {
            return Err(problem("Use a model table or a source range, not both."));
        }
        model_source(&s.doc()?.wb, model)?
    } else {
        create::source_param(s, p)?
    };
    if s.doc()?.wb.protected_structure {
        return Err(other("The workbook is protected and cannot be changed."));
    }
    let (headers, rows) = render(s, &report, &source)?;
    let height = rows.len() + 1;
    let width = headers.len();
    let linked = report.linked;
    // Like the main source, a bare lookup range means the sheet active now, not the report's.
    let lookup = report.lookup.as_ref().map(|l| create::source_param(s, &json!({"source": l.source}))).transpose()?;
    let (at, response) = edit(s, |cx| {
        let at = create::insert_sheet_before_active(cx);
        let sheet_name = cx.wb.sheet(at).map(|sh| sh.name.clone()).ok_or(EngineError::NoDocument)?;
        {
            let sheet = cx.sheet_mut(at)?;
            for (r, row) in std::iter::once(headers).chain(rows).enumerate() {
                for (c, value) in row.into_iter().enumerate() {
                    sheet.set_value(CellRef::new(r as u32, c as u32), cell(value)?);
                }
            }
        }
        let response = json!({"sheet":sheet_name,"source":source,"rows":height,"columns":width,"snapshot":!linked});
        if linked {
            let mut params = p.clone();
            params["source"] = json!(source);
            if let Some(lookup) = lookup {
                params["lookup"]["source"] = json!(lookup);
            }
            let mut saved = definitions(&cx.wb)?;
            if saved.len() >= 64 {
                return Err(problem("This workbook already has 64 linked reports."));
            }
            let area = report_area(height as u64, width as u64)?;
            crate::cmd::round_area_as_displayed(&mut cx.wb, at, area);
            let stamp = stamp(cx.sheet_mut(at)?, area)?;
            saved.push(json!({"sheet": sheet_name, "params": params, "rows": height, "columns": width, "stamp":stamp}));
            store(&mut cx.wb, &saved)?;
        }
        cx.wb.set_active_sheet(at);
        *cx.sel = crate::Selection::default();
        cx.structural = true;
        Ok((at, response))
    })?;
    let doc = s.doc_mut()?;
    doc.sheet_selections.insert(at.min(doc.sheet_selections.len()), crate::Selection::default());
    Ok(response)
}

/// A linked report ready to refresh, and what it reads.
pub(super) struct Linked {
    /// Its place in the saved definitions.
    at: usize,
    pub index: usize,
    pub sheet: String,
    report: Report,
    source: String,
    pub reads: Vec<(usize, RangeRef)>,
}

/// The linked reports of a workbook, and those that can't refresh.
#[derive(Default)]
pub(super) struct LinkedReports {
    pub ready: Vec<Linked>,
    pub errors: Vec<Json>,
    /// The sheets of the reports that can't refresh: they keep old values.
    pub stale: Vec<usize>,
}

fn linked_report(s: &Session, definition: &Json, at: usize, index: usize) -> Result<Linked> {
    let report = Report::deserialize(&definition["params"]).map_err(problem)?;
    let wb = &s.doc()?.wb;
    let source = match &report.model {
        Some(model) => model_source(wb, model)?,
        None => create::source_param(s, &definition["params"])?,
    };
    let lookup = report.lookup.as_ref().map(|l| l.source.as_str());
    let output = report_area(definition["rows"].as_u64().unwrap_or_default(), definition["columns"].as_u64().unwrap_or_default())?;
    let reads: Vec<_> =
        std::iter::once(source.as_str()).chain(lookup).filter_map(|text| pv::resolve_source(wb, text, wb.active_sheet()).ok()).collect();
    if reads.iter().any(|(sheet, range)| *sheet == index && range.intersects(&output)) {
        // Its totals would count the totals of the refresh before.
        return Err(problem("This report reads its own results. Change its source to refresh it."));
    }
    Ok(Linked { at, index, sheet: definition["sheet"].as_str().unwrap_or_default().to_owned(), report, source, reads })
}

pub(super) fn linked_reports(s: &Session) -> Result<LinkedReports> {
    let wb = &s.doc()?.wb;
    let mut out = LinkedReports::default();
    let saved = definitions(wb)?;
    if !saved.is_empty() && wb.protected_structure {
        out.errors.push(json!({"error": "The workbook is protected and cannot be changed."}));
        out.stale = saved.iter().filter_map(|d| wb.sheet_index(d["sheet"].as_str()?)).collect();
        return Ok(out);
    }
    for (at, definition) in saved.iter().enumerate() {
        let Some(sheet_name) = definition["sheet"].as_str() else { continue };
        let Some(index) = wb.sheet_index(sheet_name) else {
            out.errors.push(json!({"report": sheet_name, "error": "The report sheet is missing."}));
            continue;
        };
        match linked_report(s, definition, at, index) {
            Ok(linked) => out.ready.push(linked),
            Err(e) => {
                out.errors.push(json!({"report": sheet_name, "error": e.to_string()}));
                out.stale.push(index);
            }
        }
    }
    Ok(out)
}

/// Re-render a linked model report from its stored definition and rewrite its
/// sheet in place. Unlinked reports stay snapshots, as before.
pub(super) fn refresh_linked(s: &mut Session, linked: &Linked) -> Result<()> {
    let (headers, rows) = render(s, &linked.report, &linked.source)?;
    let height = rows.len() + 1;
    let width = headers.len();
    let mut saved = definitions(&s.doc()?.wb)?;
    edit(s, |cx| {
        let definition = saved.get_mut(linked.at).ok_or_else(|| problem("The linked report is missing."))?;
        let old = report_area(definition["rows"].as_u64().unwrap_or_default(), definition["columns"].as_u64().unwrap_or_default())?;
        let new = report_area(height as u64, width as u64)?;
        let sheet = cx.sheet_mut(linked.index)?;
        let previous = check_output(sheet, old, new)?;
        if !definition["stamp"].is_null() && definition["stamp"] != previous {
            return Err(problem("The report output has changed. Restore it or create a new report."));
        }
        for c in old.iter().filter(|&c| !new.contains(c)) {
            sheet.set_value(c, Value::Empty);
        }
        for (r, row) in std::iter::once(headers).chain(rows).enumerate() {
            for (c, value) in row.into_iter().enumerate() {
                sheet.set_value(CellRef::new(r as u32, c as u32), cell(value)?);
            }
        }
        crate::cmd::round_area_as_displayed(&mut cx.wb, linked.index, new);
        let current = stamp(cx.sheet_mut(linked.index)?, new)?;
        // Adopt older reports only when the re-render matches the existing
        // output. An error here discards all writes in this edit.
        if definition["stamp"].is_null() && (old != new || previous != current) {
            return Err(problem("Cannot verify the previous output. Create a new report."));
        }
        // The cells and their saved extent must undo together.
        definition["rows"] = json!(height);
        definition["columns"] = json!(width);
        definition["stamp"] = json!(current);
        store(&mut cx.wb, &saved)?;
        cx.structural = true;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sales() -> Session {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range":"A1","values":[["Region","Price","Qty"],["East",2,3],["East",5,2],["West",7,1]]})).unwrap();
        s
    }

    #[test]
    fn row_products_are_aggregated_in_group_and_total_contexts() {
        let mut s = sales();
        let result = s
            .execute(
                "pivot.modelReport",
                json!({"source":"A1:C4","rows":["Region"],
            "calculatedColumns":[{"name":"Revenue","formula":"Data[Price]*Data[Qty]"}],
            "measures":[{"name":"Total","formula":"SUM(Data[Revenue])"},{"name":"Mean","formula":"AVERAGE(Data[Revenue])"}]}),
            )
            .unwrap();
        assert_eq!(result["snapshot"], true);
        let sheet = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(16.0));
        assert_eq!(sheet.value(CellRef::new(3, 1)), Value::Number(23.0));
        assert_eq!(sheet.value(CellRef::new(3, 2)), Value::Number(23.0 / 3.0));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
    }

    #[test]
    fn dependent_measures_and_columns_see_previous_results() {
        let mut s = sales();
        s.execute("pivot.modelReport", json!({
            "source":"A1:C4","table":"Order lines",
            "calculatedColumns":[{"name":"Revenue","formula":"'Order lines'[Price]*'Order lines'[Qty]"},{"name":"Tax","formula":"[Revenue]*0.25"}],
            "measures":[{"name":"Tax total","formula":"SUM('Order lines'[Tax])"},{"name":"Gross","formula":"[Tax total]+SUM('Order lines'[Revenue])"}]
        })).unwrap();
        let sheet = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(28.75));
    }

    #[test]
    fn lookup_groups_and_selection_totals_use_the_same_relationship() {
        let mut s = sales();
        s.execute("range.setValues", json!({"range":"E1","values":[["ID","Area"],["East","A"],["West","B"]]})).unwrap();
        s.execute(
            "pivot.modelReport",
            json!({"source":"A1:C4","lookup":{"source":"E1:F3","table":"Places","foreignKey":"Region","key":"ID"},
            "rows":["Places[Area]"],"measures":[
                {"name":"Revenue","formula":"SUMX(Data,Data[Price]*Data[Qty])"},
                {"name":"Share","formula":"DIVIDE([Revenue],CALCULATE([Revenue],ALLSELECTED()))"},
                {"name":"Large","formula":"COUNTROWS(FILTER(Data,Data[Qty]>1))"}
            ]}),
        )
        .unwrap();
        let sheet = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sheet.value(CellRef::new(1, 0)), Value::text("A"));
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(16.0));
        assert_eq!(sheet.value(CellRef::new(1, 2)), Value::Number(16.0 / 23.0));
        assert_eq!(sheet.value(CellRef::new(1, 3)), Value::Number(2.0));
    }

    #[test]
    fn report_errors_leave_source_untouched() {
        let mut s = sales();
        for formula in ["SUM(Data[Missing])", "SUMX(Data, SUMX(Data, 1))"] {
            assert!(s.execute("pivot.modelReport", json!({"source":"A1:C4","measures":[{"name":"Bad","formula":formula}]})).is_err());
            assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
        }
    }

    #[test]
    fn model_tables_register_list_and_remove() {
        let mut s = sales();
        assert_eq!(s.execute("data.modelList", json!({})).unwrap()["tables"], json!([]));
        let added = s.execute("data.modelAdd", json!({"name": "Sales", "source": "A1:C4"})).unwrap();
        assert_eq!(added["name"], json!("Sales"));
        assert_eq!(s.execute("data.modelList", json!({})).unwrap()["tables"].as_array().map(Vec::len), Some(1));
        // Duplicates and unresolvable sources are refused.
        assert!(s.execute("data.modelAdd", json!({"name": "sales", "source": "A1:C4"})).is_err());
        assert!(s.execute("data.modelAdd", json!({"name": "Other", "source": "NoSuchSheet!A1"})).is_err());
        s.execute("data.modelRemove", json!({"name": "SALES"})).unwrap();
        assert_eq!(s.execute("data.modelList", json!({})).unwrap()["tables"], json!([]));
        assert!(s.execute("data.modelRemove", json!({"name": "Sales"})).is_err());
    }

    #[test]
    fn a_report_can_build_from_a_registered_model_table() {
        let mut s = sales();
        s.execute("data.modelAdd", json!({"name": "Sales", "source": "A1:C4"})).unwrap();
        let result = s
            .execute(
                "pivot.modelReport",
                json!({
            "model": "Sales", "rows": ["Region"],
            "calculatedColumns": [{"name": "Revenue", "formula": "Sales[Price] * Sales[Qty]"}],
            "measures": [{"name": "Total", "formula": "SUM(Sales[Revenue])"}]}),
            )
            .unwrap();
        assert_eq!(result["snapshot"], true);
        let sheet = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(16.0));
        // Model and source range together, or an unknown model, are refused.
        assert!(
            s.execute("pivot.modelReport", json!({"model": "Sales", "source": "A1:C4", "measures": [{"name": "T", "formula": "SUM(Sales[Price])"}]}))
                .is_err()
        );
        assert!(s.execute("pivot.modelReport", json!({"model": "Missing", "measures": [{"name": "T", "formula": "SUM(Data[Price])"}]})).is_err());
    }

    #[test]
    fn linked_model_reports_follow_the_registry_instead_of_a_stale_range() {
        let mut s = sales();
        s.execute("data.modelAdd", json!({"name": "Sales", "source": "A1:C4"})).unwrap();
        s.execute(
            "pivot.modelReport",
            json!({"model": "Sales", "linked": true,
            "measures": [{"name":"Total","formula":"SUM(Sales[Price])"}]}),
        )
        .unwrap();
        s.execute("data.modelRemove", json!({"name": "Sales"})).unwrap();
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(result["refreshed"], 0);
        assert_eq!(result["errors"].as_array().unwrap().len(), 1);
        s.execute("data.modelAdd", json!({"name": "Sales", "source": "Sheet1!A1:C3"})).unwrap();
        assert_eq!(s.execute("data.refreshAll", json!({})).unwrap()["refreshed"], 1);
        let sheet = s.doc().unwrap().wb.active().unwrap();
        assert!(sheet.used_range().unwrap().iter().any(|c| sheet.value(c) == Value::Number(7.0)));
    }

    #[test]
    fn a_linked_report_that_reads_its_own_output_is_not_refreshed() {
        let mut s = sales();
        s.execute("data.modelAdd", json!({"name": "Sales", "source": "A1:C4"})).unwrap();
        s.execute(
            "pivot.modelReport",
            json!({"model": "Sales", "linked": true, "rows": ["Region"], "measures": [{"name":"Qty","formula":"SUM(Sales[Qty])"}]}),
        )
        .unwrap();
        let output = s.doc().unwrap().wb.active().unwrap().name.clone();
        s.execute("data.modelRemove", json!({"name": "Sales"})).unwrap();
        s.execute("data.modelAdd", json!({"name": "Sales", "source": format!("'{output}'!A1:B4")})).unwrap();
        let before = s.doc().unwrap().wb.active().unwrap().value(CellRef::new(3, 1));
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(result["refreshed"], 0, "{result}");
        assert!(result["errors"][0]["error"].as_str().unwrap().contains("own results"), "{result}");
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(3, 1)), before);
    }

    fn linked_sales() -> Session {
        let mut s = sales();
        s.execute(
            "pivot.modelReport",
            json!({
                "source":"A1:C4", "rows":["Region"], "linked":true,
                "measures":[{"name":"Total","formula":"SUM(Data[Price])"}]
            }),
        )
        .unwrap();
        s
    }

    #[test]
    fn linked_reports_follow_renamed_sheets_and_keep_their_lookup() {
        let mut s = sales();
        s.execute("range.setValues", json!({"range":"E1","values":[["ID","Area"],["East","A"],["West","B"]]})).unwrap();
        s.execute("data.modelAdd", json!({"name": "Sales", "source": "A1:C4"})).unwrap();
        let measures = json!([{"name":"Units","formula":"SUM(Data[Qty])"}]);
        s.execute(
            "pivot.modelReport",
            json!({"source":"A1:C4","linked":true,"lookup":{"source":"E1:F3","table":"Places","foreignKey":"Region","key":"ID"},
            "rows":["Places[Area]"],"measures":measures}),
        )
        .unwrap();
        let refreshed = |s: &mut Session| {
            let result = s.execute("data.refreshAll", json!({})).unwrap();
            assert_eq!(result["refreshed"], 1, "{result}");
        };
        // The report's own sheet is active now, where the lookup isn't.
        refreshed(&mut s);
        let wb = &s.doc().unwrap().wb;
        let (report, data) = (wb.active().unwrap().name.clone(), wb.sheet(1 - wb.active_sheet()).unwrap().name.clone());
        s.execute("sheet.rename", json!({"sheet": report, "name": "Summary"})).unwrap();
        s.execute("sheet.rename", json!({"sheet": data, "name": "Bob's data"})).unwrap();
        s.execute("cell.set", json!({"cell": "'Bob''s data'!C4", "input": "10"})).unwrap();
        refreshed(&mut s);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(2, 1)), Value::Number(10.0));
        assert_eq!(s.execute("data.modelList", json!({})).unwrap()["tables"][0]["source"], json!("'Bob''s data'!$A$1:$C$4"));
    }

    #[test]
    fn linked_reports_refresh_with_displayed_precision() {
        let mut s = sales();
        s.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
        s.execute(
            "pivot.modelReport",
            json!({"source":"A1:C4","rows":["Region"],"linked":true,"measures":[{"name":"Mean","formula":"AVERAGE(Data[Qty]) + 0.12345678912345"}]}),
        )
        .unwrap();
        for _ in 0..2 {
            let result = s.execute("data.refreshAll", json!({})).unwrap();
            assert_eq!(result["refreshed"], 1, "{result}");
        }
    }

    #[test]
    fn a_report_waits_for_the_reports_it_reads_and_stops_when_one_fails() {
        let mut s = sales();
        let report = |source: &str, column: &str| json!({"source":source,"rows":["Region"],"linked":true,"grandTotals":false,"measures":[{"name":"Units","formula":format!("SUM(Data[{column}])")}]});
        let name = |s: &Session| s.doc().unwrap().wb.active().unwrap().name.clone();
        let source = name(&s);
        s.execute("pivot.modelReport", report("A1:C4", "Qty")).unwrap();
        let first = name(&s);
        s.execute("pivot.modelReport", report("A1:B3", "Units")).unwrap();
        let second = name(&s);
        // Saved in the other order, as an edited file may have them.
        crate::cmd::commit(s.doc_mut().unwrap(), |cx| {
            let mut saved = definitions(&cx.wb)?;
            saved.reverse();
            store(&mut cx.wb, &saved)
        })
        .unwrap();
        let value = |s: &Session| {
            let wb = &s.doc().unwrap().wb;
            wb.sheet(wb.sheet_index(&second).unwrap()).unwrap().value(CellRef::new(1, 1))
        };
        s.execute("cell.set", json!({"cell": format!("'{source}'!C2"), "input": "30"})).unwrap();
        assert_eq!(s.execute("data.refreshAll", json!({})).unwrap()["refreshed"], 2);
        assert_eq!(value(&s), Value::Number(32.0));
        s.execute("cell.set", json!({"cell": format!("'{first}'!B2"), "input": "500"})).unwrap();
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(result["refreshed"], 0, "{result}");
        assert_eq!(result["errors"].as_array().map(Vec::len), Some(2), "{result}");
        assert_eq!(value(&s), Value::Number(32.0));
    }

    /// A PivotTable that reads a linked report, or the other way round, never keeps old values
    /// while counting as refreshed.
    #[test]
    fn refresh_all_orders_pivots_and_linked_reports_by_what_they_read() {
        let mut s = linked_sales();
        let name = |s: &Session| s.doc().unwrap().wb.active().unwrap().name.clone();
        let report = name(&s);
        let source = s.doc().unwrap().wb.sheet(1).unwrap().name.clone();
        let made = s
            .execute(
                "insert.pivotTable",
                json!({"source": format!("'{report}'!A1:B3"), "destination": "new", "rows": ["Region"], "values": ["Total"]}),
            )
            .unwrap();
        let pivot = made["sheet"].as_str().unwrap().to_owned();
        let last = |s: &Session, sheet: &str| {
            let sh = s.doc().unwrap().wb.sheet_index(sheet).and_then(|i| s.doc().unwrap().wb.sheet(i)).unwrap();
            let end = sh.pivots.first().map_or_else(|| sh.used_range().unwrap().end, |p| p.last_range.unwrap().end);
            sh.value(end)
        };
        assert_eq!(last(&s, &pivot), Value::Number(14.0));
        let out = s.doc().unwrap().wb.sheet_index(&pivot).and_then(|i| s.doc().unwrap().wb.sheet(i)).unwrap().pivots[0].last_range.unwrap();
        s.execute(
            "pivot.modelReport",
            json!({"source": format!("'{pivot}'!{}", out.a1()), "linked": true, "measures": [{"name": "Rows", "formula": "COUNTROWS(Data)"}, {"name": "Top", "formula": format!("MAX(Data[{}])", match s.doc().unwrap().wb.sheet(s.doc().unwrap().wb.sheet_index(&pivot).unwrap()).unwrap().value(CellRef::new(out.start.row, out.end.col)) { Value::Text(t) => t.to_string(), v => panic!("{v:?}") })}]}),
        )
        .unwrap();
        let second = name(&s);
        let undo = s.doc().unwrap().wb.clone();
        s.execute("cell.set", json!({"cell": format!("'{source}'!B4"), "input": "100"})).unwrap();
        let edited = s.doc().unwrap().wb.clone();
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!((&result["refreshed"], &result["errors"]), (&json!(3), &json!([])));
        assert_eq!(last(&s, &pivot), Value::Number(107.0), "the pivot follows this run's report");
        assert_eq!(last(&s, &second), Value::Number(107.0), "and the next report follows the pivot");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(last(&s, &pivot), Value::Number(14.0), "one step");
        assert!(*s.doc().unwrap().wb == *edited && *edited != *undo);
        // The pivot can't be rebuilt, so the report that reads it is not either.
        s.execute("sheet.activate", json!({"sheet": pivot})).unwrap();
        s.execute("review.protectSheet", json!({})).unwrap();
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(result["refreshed"], 1, "{result}");
        assert_eq!(result["errors"].as_array().map(Vec::len), Some(2), "{result}");
        assert_eq!(last(&s, &second), Value::Number(14.0));
    }

    #[test]
    fn a_deleted_report_sheet_leaves_nothing_that_writes_to_its_successor() {
        let mut s = linked_sales();
        let sheet = s.doc().unwrap().wb.active().unwrap().clone();
        s.execute("home.deleteSheet", json!({"sheet": sheet.name})).unwrap();
        assert_eq!(s.execute("data.refreshAll", json!({})).unwrap(), json!({"refreshed": 0, "errors": []}));
        s.execute("home.insertSheet", json!({"name": sheet.name})).unwrap();
        for (c, cell) in sheet.cells.iter() {
            std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap().set_value(c, cell.value.clone());
        }
        assert_eq!(s.execute("data.refreshAll", json!({})).unwrap()["refreshed"], 0);
    }

    #[test]
    fn older_linked_report_adopts_matching_output_after_reopen() {
        let s = linked_sales();
        let mut wb = (*s.doc().unwrap().wb).clone();
        let mut saved = definitions(&wb).unwrap();
        saved[0].as_object_mut().unwrap().remove("stamp");
        store(&mut wb, &saved).unwrap();
        let (back, _) = gridcraft_xlsx::read_xlsx(&gridcraft_xlsx::write_xlsx(&wb).unwrap()).unwrap();
        let mut reopened = Session::new();
        reopened.add_document(crate::DocState::new(back, None, "Sales".into(), crate::Trust::Local));
        assert_eq!(reopened.execute("data.refreshAll", json!({})).unwrap()["refreshed"], 1);
        assert!(definitions(&reopened.doc().unwrap().wb).unwrap()[0]["stamp"].is_string());
    }

    #[test]
    fn linked_refresh_preserves_manual_edits() {
        let mut s = linked_sales();
        s.execute("range.setValues", json!({"range":"B2","values":[[1234]]})).unwrap();
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(result["refreshed"], 0);
        assert_eq!(result["errors"].as_array().unwrap().len(), 1);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::new(1, 1)), Value::Number(1234.0));
    }

    #[test]
    fn growing_linked_report_preserves_neighbors_and_undo_restores_its_extent() {
        let mut s = linked_sales();
        let next = s.doc().unwrap().wb.active().unwrap().used_range().unwrap().end.row + 1;
        let dest = CellRef::new(next, 0);
        s.execute("range.setValues", json!({"range":dest.a1(),"values":[["note"]]})).unwrap();
        let source = s.doc().unwrap().wb.sheet_index("Sheet1").unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).set_active_sheet(source);
        s.execute("range.setValues", json!({"range":"A2","values":[["North"]]})).unwrap();
        let result = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(result["refreshed"], 0);
        assert_eq!(result["errors"].as_array().unwrap().len(), 1);
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).set_active_sheet(0);
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(dest), Value::Text("note".into()));
        s.execute("range.setValues", json!({"range":dest.a1(),"values":[[null]]})).unwrap();
        assert_eq!(s.execute("data.refreshAll", json!({})).unwrap()["refreshed"], 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.doc().unwrap().wb.active().unwrap().value(dest), Value::Empty);
        assert_eq!(s.execute("data.refreshAll", json!({})).unwrap()["refreshed"], 1);
    }

    #[test]
    fn linked_reports_refresh_from_their_stored_definition() {
        let mut s = sales();
        let result = s
            .execute(
                "pivot.modelReport",
                json!({
            "source":"A1:C4","rows":["Region"],"linked":true,
            "calculatedColumns":[{"name":"Revenue","formula":"Data[Price]*Data[Qty]"}],
            "measures":[{"name":"Total","formula":"SUM(Data[Revenue])"}]}),
            )
            .unwrap();
        assert_eq!(result["snapshot"], false);
        let sheet_name = result["sheet"].as_str().unwrap().to_owned();
        // A snapshot report would keep 16; a linked one follows the source.
        let source_idx = s.doc().unwrap().wb.sheet_index("Sheet1").unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).set_active_sheet(source_idx);
        s.execute("range.setValues", json!({"range":"B2","values":[[10]]})).unwrap();
        let refreshed = s.execute("data.refreshAll", json!({})).unwrap();
        assert_eq!(refreshed["refreshed"], json!(1));
        let sheet = s.doc().unwrap().wb.sheet_index(&sheet_name).and_then(|i| s.doc().unwrap().wb.sheet(i)).unwrap();
        assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(40.0));
        // An unlinked report on the same source stays a snapshot.
        s.execute(
            "pivot.modelReport",
            json!({
            "source":"A1:C4","rows":["Region"],
            "calculatedColumns":[{"name":"Revenue","formula":"Data[Price]*Data[Qty]"}],
            "measures":[{"name":"Total","formula":"SUM(Data[Revenue])"}]}),
        )
        .unwrap();
        let snapshot_name = s.doc().unwrap().wb.active().unwrap().name.clone();
        let snapshot = s.doc().unwrap().wb.active().unwrap().clone();
        let source_idx = s.doc().unwrap().wb.sheet_index("Sheet1").unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb).set_active_sheet(source_idx);
        s.execute("range.setValues", json!({"range":"B2","values":[[99]]})).unwrap();
        s.execute("data.refreshAll", json!({})).unwrap();
        let after = s.doc().unwrap().wb.sheet_index(&snapshot_name).and_then(|i| s.doc().unwrap().wb.sheet(i)).unwrap();
        assert_eq!(after.value(CellRef::new(1, 1)), snapshot.value(CellRef::new(1, 1)));
    }
}
