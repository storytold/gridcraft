//! Minimal pivot grouping over the in-memory model.
//!
//! A pivot groups a table by one or more column references and evaluates a measure once per
//! group. This is the integration point a workbook/PivotTable adapter can call; the full
//! PivotTable layout engine remains outside this crate.

use std::collections::{BTreeMap, BTreeSet};

use crate::binder::{BindError, Binder, BoundExpr};
use crate::eval::{Evaluator, FilterContext};
use crate::model::DataModel;
use crate::pivot_table::DEFAULT_MAX_CELLS;
use crate::value::{EvalError, Scalar, ScalarKey, TableColumn, TableValue};
use crate::{Expr, parse_expression};

/// One grouping field.
#[derive(Clone, Debug)]
pub struct PivotField {
    pub table: usize,
    pub column: usize,
    pub name: String,
}

/// Evaluates a measure grouped by the supplied row fields (no column fields).
pub fn pivot(model: &DataModel, measure: &str, row_fields: &[PivotField]) -> Result<TableValue, PivotError> {
    pivot_cross(model, measure, row_fields, &[])
}

/// Evaluates a measure grouped by row fields and optional column fields.
///
/// The result has one column per row field followed by one measure column per distinct column
/// group. With no column fields the result is the usual grouped table. Group order is ascending;
/// BLANK is a group of its own. Missing combinations are BLANK.
pub fn pivot_cross(model: &DataModel, measure: &str, row_fields: &[PivotField], column_fields: &[PivotField]) -> Result<TableValue, PivotError> {
    let evaluator = Evaluator::new(model)?;
    let table_index = model
        .measure_index(measure)
        .and_then(|index| model.measures.get(index))
        .and_then(|measure| measure.table.as_deref())
        .and_then(|table| model.table_index(table));
    let Some(table_index) = table_index else {
        return Err(PivotError::Eval(EvalError::new(format!(
            "measure `{measure}` has no home table; give the measure a home table, or set `PivotTable::source_table` and render through `PivotTable` instead of `pivot`/`pivot_cross`"
        ))));
    };
    // Validate the grouping fields up front: an empty measure table would otherwise skip the check
    // and return a header-only table for fields that do not belong to the measure table at all.
    validate_fields(model, table_index, row_fields)?;
    validate_fields(model, table_index, column_fields)?;
    let source = model.tables.get(table_index).ok_or_else(|| PivotError::Eval(EvalError::new("missing table")))?;

    let mut row_groups: BTreeMap<Vec<ScalarKey>, Vec<Scalar>> = BTreeMap::new();
    let mut column_groups: BTreeMap<Vec<ScalarKey>, Vec<Scalar>> = BTreeMap::new();
    for row in &source.rows {
        let row_values = group_values(row, row_fields)?;
        row_groups.entry(row_values.iter().map(crate::value::distinct_key).collect()).or_insert(row_values);
        if !column_fields.is_empty() {
            let column_values = group_values(row, column_fields)?;
            column_groups.entry(column_values.iter().map(crate::value::distinct_key).collect()).or_insert(column_values);
        }
    }
    if column_fields.is_empty() {
        column_groups.insert(Vec::new(), Vec::new());
    }
    if row_groups.len().checked_mul(column_groups.len()).is_none_or(|cells| cells > DEFAULT_MAX_CELLS) {
        return Err(PivotError::Eval(EvalError::new(format!(
            "pivot would materialize {} rows x {} columns, over the limit of {} cells",
            row_groups.len(),
            column_groups.len(),
            DEFAULT_MAX_CELLS
        ))));
    }
    // The joint tuples the source actually holds: a crossed cell with no source row must stay
    // BLANK instead of evaluating the measure in an empty invented group. Build the index only
    // after the cell budget admitted the layout, so a refused request never retains per-pair
    // metadata for its rows.
    let mut existing: BTreeSet<(Vec<ScalarKey>, Vec<ScalarKey>)> = BTreeSet::new();
    for row in &source.rows {
        let row_values = group_values(row, row_fields)?;
        let row_key: Vec<ScalarKey> = row_values.iter().map(crate::value::distinct_key).collect();
        let column_key = if column_fields.is_empty() {
            Vec::new()
        } else {
            let column_values = group_values(row, column_fields)?;
            column_values.iter().map(crate::value::distinct_key).collect()
        };
        existing.insert((row_key, column_key));
    }

    let mut columns = row_fields.iter().map(|field| TableColumn { name: field.name.clone() }).collect::<Vec<_>>();
    let column_headers: Vec<(Vec<ScalarKey>, Vec<Scalar>)> = column_groups.into_iter().collect();
    if column_fields.is_empty() {
        columns.push(TableColumn { name: measure.to_string() });
    } else {
        for (_, values) in &column_headers {
            // Headers show calendar text for dates and whole numbers without `.0`, as Excel does.
            columns.push(TableColumn { name: values.iter().map(|value| value.to_dax_text()).collect::<Vec<_>>().join(" | ") });
        }
    }

    let mut rows = Vec::with_capacity(row_groups.len());
    let mut scratch_retries = 0usize;
    for (row_key, row_values) in row_groups {
        let mut out = row_values;
        for (column_key, _) in &column_headers {
            if !existing.contains(&(row_key.clone(), column_key.clone())) {
                out.push(Scalar::Blank);
                continue;
            }
            let mut filters = FilterContext::default();
            for (field, key) in row_fields.iter().zip(&row_key) {
                crate::pivot_table::narrow_to_key(&mut filters, field.table, field.column, key);
            }
            for (field, key) in column_fields.iter().zip(column_key) {
                crate::pivot_table::narrow_to_key(&mut filters, field.table, field.column, key);
            }
            // `pivot_cross` emits only leaf rows and leaf columns, so each cell's active grouping
            // scope is every row field and every column field, matching `PivotTable::render`.
            let scope: Vec<(usize, usize)> = row_fields.iter().chain(column_fields).map(|field| (field.table, field.column)).collect();
            let value = evaluator.evaluate_measure_with_scratch_retry(
                measure,
                filters,
                Some(scope),
                &mut scratch_retries,
                crate::eval::MAX_RENDER_SCRATCH_RETRIES,
            )?;
            out.push(value);
        }
        rows.push(out);
    }
    Ok(TableValue::new(columns, rows))
}

fn validate_fields(model: &DataModel, table_index: usize, fields: &[PivotField]) -> Result<(), PivotError> {
    let table = model.tables.get(table_index).ok_or_else(|| PivotError::Eval(EvalError::new("missing table")))?;
    for field in fields {
        if field.table != table_index {
            return Err(PivotError::Eval(EvalError::new("pivot fields must belong to the measure table")));
        }
        if field.column >= table.columns.len() {
            return Err(PivotError::Eval(EvalError::new(format!("pivot field `{}` names a column the measure table does not have", field.name))));
        }
    }
    Ok(())
}

fn group_values(row: &[Scalar], fields: &[PivotField]) -> Result<Vec<Scalar>, PivotError> {
    let mut values = Vec::with_capacity(fields.len());
    for field in fields {
        values.push(row.get(field.column).cloned().unwrap_or(Scalar::Blank));
    }
    Ok(values)
}

/// Parses field references such as `Sales[Region]` against the model.
pub fn pivot_fields(model: &DataModel, fields: &[String]) -> Result<Vec<PivotField>, PivotError> {
    let binder = Binder::new(model);
    let mut out = Vec::with_capacity(fields.len());
    for field in fields {
        let expr: Expr = parse_expression(field).map_err(|error| PivotError::Bind(BindError { message: error.message, span: error.span }))?;
        let bound = binder.bind_expression(&expr)?;
        let BoundExpr::Column { table, column } = bound else {
            return Err(PivotError::Bind(BindError { message: format!("pivot field `{field}` is not a column reference"), span: expr.span }));
        };
        let name =
            model.tables.get(table).and_then(|table| table.columns.get(column)).map(|column| column.name.clone()).unwrap_or_else(|| field.clone());
        out.push(PivotField { table, column, name });
    }
    Ok(out)
}

#[derive(Debug, thiserror::Error)]
pub enum PivotError {
    #[error(transparent)]
    Bind(#[from] BindError),
    #[error(transparent)]
    Eval(#[from] EvalError),
}
