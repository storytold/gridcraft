//! Get & Transform: evaluating the queries a workbook keeps (`gridcraft_model::query`) into
//! tables, and loading those into worksheets.
//!
//! A query is a source plus an ordered list of typed steps; evaluation runs the source, then
//! each step, and is deterministic for the same inputs (no hash-order dependence, no clock).
//! Files are read with [`crate::io::read_file_capped`], so automation roots and the macro sandbox
//! hold, and only when the workbook's queries may read files (`DocState::queries_allowed`).

pub mod formats;
pub mod load;
pub mod sources;
pub mod steps;
pub mod types;

use std::collections::HashMap;
use std::sync::Arc;

use gridcraft_core::Value;
use gridcraft_model::Workbook;
use gridcraft_model::query::{ColType, Query};

/// Most rows a query table holds: a worksheet's, its header still among them when it is read.
pub const MAX_ROWS: usize = 1_048_576;
/// Most columns.
pub const MAX_COLUMNS: usize = 16_384;
/// Deepest chain of queries referring to queries.
pub const MAX_QUERY_DEPTH: usize = 32;

pub type QResult<T> = std::result::Result<T, String>;

/// A query result: named, typed columns and rows of values (every row as wide as `columns`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QTable {
    pub columns: Vec<String>,
    pub types: Vec<ColType>,
    pub rows: Vec<Vec<Value>>,
    /// The source is comma-separated text, whose numbers have a decimal point in any region.
    pub comma_separated: bool,
}

impl QTable {
    pub fn with_columns(columns: Vec<String>) -> QTable {
        let n = columns.len();
        QTable { columns, types: vec![ColType::Any; n], ..QTable::default() }
    }
    /// Adds a row, padded or cut to the table's width; rows past [`MAX_ROWS`] are dropped.
    pub fn push_row(&mut self, mut row: Vec<Value>) {
        if self.rows.len() >= MAX_ROWS {
            return;
        }
        row.resize(self.columns.len(), Value::Empty);
        self.rows.push(row);
    }
    /// A column's index, or Power Query's error for a missing column.
    pub fn col(&self, name: &str) -> QResult<usize> {
        self.columns.iter().position(|c| c == name).ok_or_else(|| format!("The column '{name}' of the table wasn't found."))
    }
    pub fn cols(&self, names: &[String]) -> QResult<Vec<usize>> {
        names.iter().map(|n| self.col(n)).collect()
    }
    /// The columns at `idx`, in that order.
    pub fn project(self, idx: &[usize]) -> QTable {
        let columns = idx.iter().filter_map(|&i| self.columns.get(i).cloned()).collect();
        let types = idx.iter().filter_map(|&i| self.types.get(i).copied()).collect();
        let rows = self.rows.into_iter().map(|r| idx.iter().map(|&i| r.get(i).cloned().unwrap_or_default()).collect()).collect();
        QTable { columns, types, rows, comma_separated: false }
    }
}

/// Something a source offers in the Navigator: a sheet, a table or a defined name.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct NavItem {
    pub name: String,
    pub kind: String,
    pub detail: String,
}

/// Makes column names unique: a repeat of `Name` becomes `Name_1`.
pub fn unique_names(names: &mut [String]) {
    let mut taken: std::collections::HashSet<String> = names.iter().cloned().collect();
    // The next suffix to try per name, so thousands of equal headers stay linear.
    let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for n in names.iter_mut() {
        let Some(k) = next.get_mut(n.as_str()) else {
            next.insert(n.clone(), 1);
            continue;
        };
        let mut cand = format!("{n}_{k}");
        while !taken.insert(cand.clone()) {
            *k += 1;
            cand = format!("{n}_{k}");
        }
        *n = cand;
    }
}

/// `base`, or `base_1`, `base_2`… when `existing` already has it.
pub fn unique_name(existing: &[String], base: &str) -> String {
    if !existing.iter().any(|c| c == base) {
        return base.to_string();
    }
    (1..).map(|k| format!("{base}_{k}")).find(|c| !existing.contains(c)).unwrap_or_else(|| base.to_string())
}

/// What evaluating queries needs: the workbook (for its tables and other queries) and whether files
/// may be read.
pub struct EvalCx<'a> {
    pub wb: &'a Workbook,
    /// `Ok` when this workbook's queries may read files; else why not.
    pub files: Result<(), String>,
    /// A definition that takes precedence over the workbook's query of the same name (one being
    /// previewed before it is saved).
    pub draft: Option<&'a Query>,
    /// The name `draft` is saved under now, when it is being renamed: what reads that query will
    /// read `draft`.
    pub draft_was: Option<&'a str>,
    stack: Vec<String>,
    /// Queries already evaluated, by lower-case name. Without it, a chain of queries that each
    /// read the one before twice would take twice as long per link.
    pub done: HashMap<String, Arc<QTable>>,
}

impl<'a> EvalCx<'a> {
    pub fn new(wb: &'a Workbook, files: Result<(), String>) -> EvalCx<'a> {
        EvalCx { wb, files, draft: None, draft_was: None, stack: vec![], done: HashMap::new() }
    }

    /// Evaluates `q` through its first `steps` applied steps (all of them when `None`; 0 is the
    /// Source step alone).
    pub fn evaluate(&mut self, q: &Query, steps: Option<usize>) -> QResult<Arc<QTable>> {
        let key = q.name.to_ascii_lowercase();
        if self.stack.contains(&key) {
            return Err(format!("A cyclic reference was encountered: the query '{}' refers to itself.", q.name));
        }
        if self.stack.len() >= MAX_QUERY_DEPTH {
            return Err("Queries refer to each other too deeply.".into());
        }
        if steps.is_none()
            && let Some(t) = self.done.get(&key)
        {
            return Ok(t.clone());
        }
        self.stack.push(key.clone());
        let r = self.run(q, steps);
        self.stack.pop();
        let t = Arc::new(r?);
        if steps.is_none() {
            self.done.insert(key, t.clone());
        }
        Ok(t)
    }

    fn run(&mut self, q: &Query, steps: Option<usize>) -> QResult<QTable> {
        let mut t = sources::table(self, &q.source)?;
        for step in q.steps.iter().take(steps.unwrap_or(usize::MAX)) {
            let name = if step.name.is_empty() { step.op.default_name() } else { step.name.as_str() };
            t = steps::apply(self, t, &step.op).map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(t)
    }

    /// Evaluates the query called `name` (Reference, Merge and Append read other queries).
    pub fn evaluate_named(&mut self, name: &str) -> QResult<Arc<QTable>> {
        let wb = self.wb;
        let same = |q: &&Query| q.name.eq_ignore_ascii_case(name);
        let q = self
            .draft
            .filter(|q| same(q) || self.draft_was.is_some_and(|was| was.eq_ignore_ascii_case(name)))
            .or_else(|| wb.queries.iter().find(same))
            .ok_or_else(|| format!("The query '{name}' wasn't found."))?;
        self.evaluate(q, None)
    }
}

#[cfg(test)]
mod tests;
