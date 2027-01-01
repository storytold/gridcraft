//! The GridCraft engine façade.
//!
//! Every user-visible action is a command with a stable id (`cell.set`, `home.bold`,
//! `data.sortAscending`…) and JSON parameters. The egui UI, the CLI, the control channel and MCP
//! all go through [`Session::execute`], so every action is scriptable and journaled.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod catalog;
pub mod cf;
pub mod chart_data;
mod chart_svg;
mod clip_html;
pub mod cmd;
pub mod collab;
pub mod display;
pub mod file_access;
pub mod fill;
pub mod io;
pub mod links;
pub mod live;
pub mod macros;
pub mod outline;
pub mod paper;
pub mod pivot;
pub mod pivot_calc;
pub mod recent;
pub mod record;
pub mod sample;
pub mod selection;
pub mod tables;
pub mod windows;

use std::sync::Arc;

use gridcraft_calc::Calc;
use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::Workbook;
use serde::Serialize;
use serde_json::Value as Json;

pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command, register_test_command};
pub use gridcraft_calc as calc;
pub use gridcraft_collab as collab_core;
pub use gridcraft_core as core;
pub use gridcraft_formula as formula;
pub use gridcraft_functions as functions;
pub use gridcraft_math as math;
pub use gridcraft_model as model;
pub use gridcraft_numfmt as numfmt;
pub use gridcraft_plugin as plugin;
pub use selection::Selection;
pub use windows::{Target, TargetGuard, WindowState, WindowView};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown command `{0}`")]
    UnknownCommand(String),
    #[error("command `{0}` is not available right now: {1}")]
    Disabled(String, String),
    #[error("invalid parameters for `{cmd}`: {msg}")]
    BadParams { cmd: String, msg: String },
    #[error("no workbook open")]
    NoDocument,
    #[error("{0}")]
    Other(String),
    /// The command would replace something; run it again with `overwrite: true` to go ahead.
    #[error("confirm: {0} (run again with `overwrite: true`)")]
    Confirm(String),
    /// Active content (a macro) asks to run; run it again with `approve: true` to allow it.
    #[error("approve: {0} (run again with `approve: true`)")]
    Approve(String),
    #[error("internal error in `{0}` (the workbook was kept as it was): {1}")]
    Internal(String, String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub label: String,
    pub wb: Arc<Workbook>,
    pub selection: Selection,
    /// Estimate of storage this snapshot retains beyond the next workbook version.
    pub retained_bytes: usize,
}

/// An undo group opened with [`Session::group_begin`]. Hand it back to [`Session::group_end`]
/// (keep the changes as one undo step) or [`Session::group_rollback`] (undo them all).
#[derive(Debug, PartialEq, Eq)]
#[must_use = "an undo group stays open until it is ended or rolled back"]
pub struct GroupToken {
    id: u64,
    doc: u64,
}

impl GroupToken {
    /// The uid of the document the group belongs to.
    pub fn doc(&self) -> u64 {
        self.doc
    }
}

/// A row/column positional map: the remote identity change, optionally composed with the open
/// group's own already-published structural ops (`L⁻¹ ∘ R ∘ L`) so snapshot positions land in
/// the rolled-back workbook's coordinates.
struct AxisRemap<'a> {
    diff: Option<&'a gridcraft_collab::LineDiff>,
    local: &'a [gridcraft_collab::StructOp],
    /// The rebased forward ops whose inverse rollback publishes on the new replica lines.
    rollback: &'a [gridcraft_collab::StructOp],
    uid: u64,
    sheet: &'a str,
    axis: gridcraft_collab::Axis,
    compose_local: bool,
}

impl AxisRemap<'_> {
    fn is_identity(&self) -> bool {
        if self.compose_local && !self.local.is_empty() {
            return false;
        }
        self.diff.is_none_or(|d| d.is_identity())
    }

    fn map(&self, p: u32) -> Option<u32> {
        if !self.compose_local {
            return match self.diff {
                Some(d) => d.map(p),
                None => Some(p),
            };
        }
        let q = match apply_local_struct(self.local, self.uid, self.sheet, self.axis, p, false) {
            Some(q) => q,
            // A line the group deleted locally is restored by the rollback: it must not act as a
            // remote deletion of the snapshot's content.
            None => {
                return match self.diff {
                    Some(d) => d.map(p),
                    None => Some(p),
                };
            }
        };
        let q = match self.diff {
            Some(d) => d.map(q)?,
            None => q,
        };
        apply_local_struct(self.rollback, self.uid, self.sheet, self.axis, q, true).or(Some(q))
    }
}

fn struct_op_on(op: &gridcraft_collab::StructOp, uid: u64, sheet: &str) -> bool {
    if op.sheet_uid != 0 { op.sheet_uid == uid } else { op.sheet == sheet }
}

fn map_struct_op(op: &gridcraft_collab::StructOp, p: u32) -> Option<u32> {
    if let Some(to) = op.move_to {
        let end = op.at.saturating_add(op.count);
        if (op.at..end).contains(&p) {
            return Some(to.saturating_add(p - op.at));
        }
        let q = if p < op.at { p } else { p.saturating_sub(op.count) };
        return Some(if q >= to { q.saturating_add(op.count) } else { q });
    }
    if op.insert {
        if p >= op.at { p.checked_add(op.count) } else { Some(p) }
    } else if p < op.at {
        Some(p)
    } else if p < op.at.saturating_add(op.count) {
        None
    } else {
        Some(p - op.count)
    }
}

fn apply_local_struct(
    ops: &[gridcraft_collab::StructOp],
    uid: u64,
    sheet: &str,
    axis: gridcraft_collab::Axis,
    mut p: u32,
    inverse: bool,
) -> Option<u32> {
    if !inverse {
        for op in ops {
            if op.axis == axis && struct_op_on(op, uid, sheet) {
                p = map_struct_op(op, p)?;
            }
        }
        return Some(p);
    }
    for op in ops.iter().rev() {
        if op.axis != axis || !struct_op_on(op, uid, sheet) {
            continue;
        }
        let inv = if let Some(to) = op.move_to {
            gridcraft_collab::StructOp { at: to, count: op.count, insert: true, move_to: Some(op.at), ..op.clone() }
        } else {
            gridcraft_collab::StructOp { insert: !op.insert, move_to: None, ..op.clone() }
        };
        p = map_struct_op(&inv, p)?;
    }
    Some(p)
}

/// The insert or delete a line diff represents, when it is one (moves are not formula-adjusted).
fn line_formula_edit(diff: &gridcraft_collab::LineDiff, axis: gridcraft_formula::adjust::Axis) -> Option<gridcraft_formula::adjust::Edit> {
    use gridcraft_formula::adjust::Edit;
    let map = &diff.old_to_new;
    if let Some(at) = map.iter().position(|m| m.is_none()) {
        let mut count = 0usize;
        while at + count < map.len() && map[at + count].is_none() {
            count += 1;
        }
        let ok = (0..at).all(|i| map[i] == Some(i as u32)) && ((at + count)..map.len()).all(|i| map[i] == Some((i - count) as u32));
        if ok && count > 0 {
            return Some(Edit::Delete { axis, at: at as u32, count: count as u32 });
        }
        return None;
    }
    for (i, m) in map.iter().enumerate() {
        let n = (*m)?;
        let i = i as u32;
        if n != i {
            if n < i {
                return None;
            }
            let count = n - i;
            if ((i as usize)..map.len()).all(|j| map[j] == Some(j as u32 + count)) {
                return Some(Edit::Insert { axis, at: i, count });
            }
            return None;
        }
    }
    None
}

/// Applies structural edits to a cell's formula references (`host` is the sheet holding the
/// formula, `target` the sheet the edits happened on).
fn adjust_cell_formula(cell: &mut gridcraft_model::Cell, host: &str, target: &str, edits: &[gridcraft_formula::adjust::Edit]) {
    if edits.is_empty() {
        return;
    }
    let Some(f) = cell.formula.as_mut() else { return };
    let expr = match f.expr.clone() {
        Some(e) => e,
        None => match gridcraft_formula::parse(f.text.trim_start_matches('=')) {
            Ok(parsed) => Arc::new(parsed),
            Err(_) => return,
        },
    };
    let mut e = (*expr).clone();
    for ed in edits {
        e = gridcraft_formula::adjust::adjust(e, host, target, ed);
    }
    let text = if f.text.starts_with('=') { format!("={}", gridcraft_formula::print(&e)) } else { gridcraft_formula::print(&e) };
    let f = Arc::make_mut(f);
    f.text = text;
    f.expr = Some(Arc::new(e));
}

fn adjust_sheet_formulas(sh: &mut gridcraft_model::Sheet, host: &str, target: &str, edit: &gridcraft_formula::adjust::Edit) {
    let positions: Vec<CellRef> = sh.cells.iter().filter(|(_, c)| c.formula.is_some()).map(|(p, _)| p).collect();
    for p in positions {
        if let Some(mut cell) = sh.cells.get(p).cloned() {
            adjust_cell_formula(&mut cell, host, target, std::slice::from_ref(edit));
            sh.cells.set(p, cell);
        }
    }
}

#[derive(Clone)]
enum RollbackFormulaEdit {
    Standard(gridcraft_formula::adjust::Edit),
    LineMove { axis: gridcraft_formula::adjust::Axis, at: u32, count: u32, to: u32 },
}

fn rollback_formula_edit(op: &gridcraft_collab::StructOp) -> RollbackFormulaEdit {
    use gridcraft_formula::adjust::{Axis as FAxis, Edit};
    let axis = match op.axis {
        gridcraft_collab::Axis::Rows => FAxis::Rows,
        gridcraft_collab::Axis::Cols => FAxis::Cols,
    };
    if let Some(to) = op.move_to {
        RollbackFormulaEdit::LineMove { axis, at: to, count: op.count, to: op.at }
    } else if op.insert {
        RollbackFormulaEdit::Standard(Edit::Delete { axis, at: op.at, count: op.count })
    } else {
        RollbackFormulaEdit::Standard(Edit::Insert { axis, at: op.at, count: op.count })
    }
}

fn rollback_formula_edits_by_sheet(
    ops: &[gridcraft_collab::StructOp],
    sheets: &[Arc<gridcraft_model::Sheet>],
) -> Vec<(String, Vec<RollbackFormulaEdit>)> {
    let mut out: Vec<(String, Vec<RollbackFormulaEdit>)> = Vec::new();
    for op in ops.iter().rev() {
        let target = if op.sheet_uid != 0 {
            sheets.iter().find(|s| s.uid.get() == op.sheet_uid).map(|s| s.name.clone()).unwrap_or_else(|| op.sheet.clone())
        } else {
            op.sheet.clone()
        };
        let edit = rollback_formula_edit(op);
        if let Some((_, list)) = out.iter_mut().find(|(name, _)| *name == target) {
            list.push(edit);
        } else {
            out.push((target, vec![edit]));
        }
    }
    out
}

fn apply_rollback_formula_edits(cell: &mut gridcraft_model::Cell, host: &str, target: &str, edits: &[RollbackFormulaEdit]) {
    if edits.is_empty() {
        return;
    }
    let Some(f) = cell.formula.as_mut() else { return };
    let expr = match f.expr.clone() {
        Some(e) => e,
        None => match gridcraft_formula::parse(f.text.trim_start_matches('=')) {
            Ok(parsed) => Arc::new(parsed),
            Err(_) => return,
        },
    };
    let mut e = (*expr).clone();
    for ed in edits {
        e = match ed {
            RollbackFormulaEdit::Standard(edit) => gridcraft_formula::adjust::adjust(e, host, target, edit),
            RollbackFormulaEdit::LineMove { axis, at, count, to } => gridcraft_formula::adjust::move_lines(e, host, target, *axis, *at, *count, *to),
        };
    }
    let text = if f.text.starts_with('=') { format!("={}", gridcraft_formula::print(&e)) } else { gridcraft_formula::print(&e) };
    let f = Arc::make_mut(f);
    f.text = text;
    f.expr = Some(Arc::new(e));
}

/// Rebases open undo-group snapshots on remote collaboration changes so a rollback keeps the
/// collaborators' edits while still undoing the group's local edits.
/// Remaps every position-bearing feature of `sh` through remote row/column identity changes.
/// Rehosts a conditional-format or data-validation rule's relative formulas for the mapped
/// ranges, then applies the structural reference adjustment to them, as the native rule path
/// does: the formula moves with the cell that becomes the surviving top-left before the
/// edit, and then every reference moves as the inserted/deleted lines move it.
fn rehost_mapped_rule(
    mut formulas: Vec<&mut String>,
    before: &[RangeRef],
    after: &[RangeRef],
    edits: &[gridcraft_formula::adjust::Edit],
    sheet_name: &str,
) {
    let (Some(from), Some(to)) = (RangeRef::top_left(before), RangeRef::top_left(after)) else {
        return;
    };
    // The pre-edit position of the cell that ends up at the new top-left (for a move-only diff
    // there are no structural edits: the old behaviour shifts by the range's displacement).
    let at = edits.iter().rev().fold(to, |c, e| crate::cmd::sheet::pre_image(e, c));
    if at != from {
        for f in formulas.iter_mut() {
            **f = crate::cmd::data::move_rule_formula(f, from, at);
        }
    }
    for f in formulas {
        adjust_rule_formula(f, sheet_name, edits);
    }
}

/// Applies structural edits to a rule's formula text, keeping text that doesn't parse or doesn't
/// change as written.
fn adjust_rule_formula(f: &mut String, sheet_name: &str, edits: &[gridcraft_formula::adjust::Edit]) {
    if edits.is_empty() {
        return;
    }
    let eq = f.starts_with('=');
    let Ok(parsed) = gridcraft_formula::parse(f.trim_start_matches('=')) else { return };
    let mut e = parsed.clone();
    for ed in edits {
        e = gridcraft_formula::adjust::adjust(e, sheet_name, sheet_name, ed);
    }
    if e != parsed {
        *f = format!("{}{}", if eq { "=" } else { "" }, gridcraft_formula::print(&e));
    }
}

fn remap_sheet_lines(
    sh: &mut gridcraft_model::Sheet,
    rows: &AxisRemap<'_>,
    cols: &AxisRemap<'_>,
    sheet_name: &str,
    edits: &[gridcraft_formula::adjust::Edit],
) {
    let map_cell = |c: CellRef| -> Option<CellRef> { Some(CellRef::new(rows.map(c.row)?, cols.map(c.col)?)) };
    // The lines a range covers, mapped to their new places: a moved line can split a range into
    // several runs, and a deleted one leaves a hole.
    let map_runs = |ax: &AxisRemap<'_>, a: u32, b: u32| -> Vec<(u32, u32)> {
        if ax.is_identity() {
            return vec![(a, b)];
        }
        let mut images: Vec<u32> = Vec::new();
        let mut i = a;
        loop {
            if let Some(n) = ax.map(i) {
                images.push(n);
            }
            if i == b || i == u32::MAX {
                break;
            }
            i += 1;
        }
        images.sort_unstable();
        images.dedup();
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for n in images {
            match runs.last_mut() {
                Some((_, e)) if n == *e + 1 => *e = n,
                _ => runs.push((n, n)),
            }
        }
        runs
    };
    let map_ranges = |r: RangeRef| -> Vec<RangeRef> {
        let rr = map_runs(rows, r.start.row, r.end.row);
        let cc = map_runs(cols, r.start.col, r.end.col);
        let mut out = Vec::new();
        for (r0, r1) in &rr {
            for (c0, c1) in &cc {
                out.push(RangeRef::new(CellRef::new(*r0, *c0), CellRef::new(*r1, *c1)));
            }
        }
        out
    };
    let map_range = |r: RangeRef| -> Option<RangeRef> { map_ranges(r).into_iter().next() };
    // Cells.
    let cells: Vec<(CellRef, gridcraft_model::Cell)> = sh.cells.iter().map(|(p, c)| (p, c.clone())).collect();
    sh.cells = Default::default();
    for (p, mut c) in cells {
        if let Some(np) = map_cell(p) {
            adjust_cell_formula(&mut c, sheet_name, sheet_name, edits);
            sh.cells.set(np, c);
        }
    }
    // Row and column properties.
    for (lines, ax) in [(&mut sh.rows, rows), (&mut sh.cols, cols)] {
        let old = std::mem::take(lines);
        for (k, v) in old {
            if let Some(n) = ax.map(k) {
                lines.insert(n, v);
            }
        }
    }
    // Ranges: merges, conditional formats, validations, edit ranges, auto-filter.
    sh.merges = sh.merges.iter().filter_map(|m| map_range(*m)).filter(|m| !m.is_single()).collect();
    for cf in sh.cond_formats.iter_mut() {
        let before = std::mem::take(&mut cf.ranges);
        let after: Vec<RangeRef> = before.iter().flat_map(|r| map_ranges(*r)).collect();
        rehost_mapped_rule(cf.rule.relative_formulas_mut(), &before, &after, edits, sheet_name);
        cf.ranges = after;
    }
    sh.cond_formats.retain(|cf| !cf.ranges.is_empty());
    for dv in sh.validations.iter_mut() {
        let before = std::mem::take(&mut dv.ranges);
        let after: Vec<RangeRef> = before.iter().flat_map(|r| map_ranges(*r)).collect();
        rehost_mapped_rule(dv.formulas_mut(), &before, &after, edits, sheet_name);
        dv.ranges = after;
    }
    sh.validations.retain(|dv| !dv.ranges.is_empty());
    for er in sh.edit_ranges.iter_mut() {
        let before = std::mem::take(&mut er.ranges);
        er.ranges = before.iter().flat_map(|r| map_ranges(*r)).collect();
    }
    sh.edit_ranges.retain(|er| !er.ranges.is_empty());
    let mapped_af = sh.autofilter.as_ref().and_then(|af| {
        let rr = map_runs(rows, af.range.start.row, af.range.end.row);
        let cc = map_runs(cols, af.range.start.col, af.range.end.col);
        let (Some((r0, _)), Some((_, r1)), Some((c0, _)), Some((_, c1))) = (rr.first(), rr.last(), cc.first(), cc.last()) else {
            return None;
        };
        Some(RangeRef::new(CellRef::new(*r0, *c0), CellRef::new(*r1, *c1)))
    });
    if sh.autofilter.is_some() {
        match mapped_af {
            Some(r) => {
                if let Some(af) = sh.autofilter.as_mut() {
                    af.range = r;
                }
            }
            None => sh.autofilter = None,
        }
    }
    // Tables: range and column identities follow their columns.
    for t in sh.tables.iter_mut() {
        let old_start = t.range.start.col;
        let rr = map_runs(rows, t.range.start.row, t.range.end.row);
        let cc = map_runs(cols, t.range.start.col, t.range.end.col);
        let (Some(r0), Some(r1), Some(c0), Some(c1)) = (rr.first(), rr.last(), cc.first(), cc.last()) else {
            t.range = RangeRef::default();
            continue;
        };
        let nr = RangeRef::new(CellRef::new(r0.0, c0.0), CellRef::new(r1.1, c1.1));
        if !cols.is_identity() {
            let width = (nr.end.col - nr.start.col + 1) as usize;
            let mut slots: Vec<Option<gridcraft_model::TableColumn>> = (0..width).map(|_| None).collect();
            for (i, col) in t.columns.iter().enumerate() {
                let old_abs = old_start.saturating_add(i as u32);
                if let Some(nc) = cols.map(old_abs)
                    && nc >= nr.start.col
                    && nc <= nr.end.col
                    && let Some(slot) = slots.get_mut((nc - nr.start.col) as usize)
                {
                    *slot = Some(col.clone());
                }
            }
            t.columns = slots
                .into_iter()
                .enumerate()
                .map(|(i, slot)| {
                    slot.unwrap_or_else(|| gridcraft_model::TableColumn {
                        name: format!("Column{}", i + 1),
                        totals: gridcraft_model::TotalsFn::None,
                        totals_label: None,
                        formula: None,
                        unique_name: None,
                        query_field_id: None,
                        xml: None,
                    })
                })
                .collect();
            t.filter = t
                .filter
                .iter()
                .filter_map(|(off, crit)| {
                    let old_abs = old_start.saturating_add(*off);
                    let nc = cols.map(old_abs)?;
                    (nc >= nr.start.col && nc <= nr.end.col).then(|| (nc - nr.start.col, crit.clone()))
                })
                .collect();
        }
        t.range = nr;
    }
    sh.tables.retain(|t| t.range != RangeRef::default() && !t.columns.is_empty());
    // Cell maps.
    sh.comments = std::mem::take(&mut sh.comments).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    sh.hyperlinks = std::mem::take(&mut sh.hyperlinks).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    sh.cell_pictures = std::mem::take(&mut sh.cell_pictures).into_iter().filter_map(|(c, v)| map_cell(c).map(|c| (c, v))).collect();
    // Floating objects follow their anchor cell; absolute ones stay where they are.
    for a in sh.object_anchors_mut() {
        if a.mode == gridcraft_model::AnchorMode::Absolute {
            continue;
        }
        a.cell = CellRef::new(rows.map(a.cell.row).unwrap_or(a.cell.row), cols.map(a.cell.col).unwrap_or(a.cell.col));
    }
    sh.sparklines.retain_mut(|sp| match map_cell(sp.cell) {
        Some(c) => {
            sp.cell = c;
            true
        }
        None => false,
    });
    sh.print.print_area = sh.print.print_area.and_then(map_range);
    if let Some((a, b)) = sh.print.title_rows {
        sh.print.title_rows = rows.map(a).zip(rows.map(b));
    }
    if let Some((a, b)) = sh.print.title_cols {
        sh.print.title_cols = cols.map(a).zip(cols.map(b));
    }
    for pt in sh.pivots.iter_mut() {
        if let Some(c) = map_cell(pt.anchor) {
            pt.anchor = c;
        }
        pt.last_range = pt.last_range.and_then(map_range);
    }
    sh.view_active = map_cell(sh.view_active).unwrap_or(sh.view_active);
    sh.view_top_left = map_cell(sh.view_top_left).unwrap_or(sh.view_top_left);
    sh.spill.clear();
    sh.spill_ranges.clear();
}

/// Merges remote defined-name changes between `old` and `new` into the rollback snapshot by
/// name and scope identity (sheet uid), keeping group-local name edits reversible, and remaps
/// each scope to the snapshot's final sheet order.
fn merge_rebase_names(
    wb: &mut Workbook,
    old: &Workbook,
    new: &Workbook,
    renames: &[(String, String)],
    snap_names: &[(gridcraft_model::DefinedName, Option<u64>)],
    snap_keys: &std::collections::HashSet<(String, Option<u64>)>,
) {
    let key = |n: &gridcraft_model::DefinedName, sheets: &[Arc<gridcraft_model::Sheet>]| -> (String, Option<u64>) {
        (n.name.to_ascii_lowercase(), n.scope.and_then(|si| sheets.get(si)).map(|s| s.uid.get()))
    };
    // The snapshot's names were rewritten into the peer's rename coordinates; bring the old
    // names into the same coordinates before comparing them, or a peer's rename + edit looks
    // like a change to a differently spelled definition.
    let old_names: Vec<gridcraft_model::DefinedName> = if renames.is_empty() {
        old.names.clone()
    } else {
        old.names
            .iter()
            .map(|n| {
                let mut n = n.clone();
                if let Ok(e) = gridcraft_formula::parse_name(&n.formula) {
                    let before = gridcraft_formula::print(&e);
                    let after = gridcraft_formula::print(&gridcraft_formula::adjust::rename_sheets(e, renames));
                    if after != before {
                        n.formula = if n.formula.starts_with('=') { format!("={after}") } else { after };
                    }
                }
                n
            })
            .collect()
    };
    let old_map: std::collections::HashMap<(String, Option<u64>), &gridcraft_model::DefinedName> =
        old_names.iter().map(|n| (key(n, &old.sheets), n)).collect();
    let new_map: std::collections::HashMap<(String, Option<u64>), &gridcraft_model::DefinedName> =
        new.names.iter().map(|n| (key(n, &new.sheets), n)).collect();
    let scope_of_final = |sheets: &[Arc<gridcraft_model::Sheet>], uid: Option<u64>| -> Option<Option<usize>> {
        match uid {
            None => Some(None),
            Some(u) => sheets.iter().position(|s| s.uid.get() == u).map(Some),
        }
    };
    let mut merged: Vec<gridcraft_model::DefinedName> = Vec::new();
    for (snap, scope_uid) in snap_names {
        let k = (snap.name.to_ascii_lowercase(), *scope_uid);
        // The maps are keyed by the scope's sheet identity, so a reordered sheet's numeric index
        // is not part of the comparison: only the definition's content decides what changed.
        match (old_map.get(&k), new_map.get(&k)) {
            (Some(o), None) if same_definition(o, snap) => continue,
            (Some(o), Some(nw)) if !same_definition(o, nw) && same_definition(o, snap) => {
                if let Some(scope) = scope_of_final(&wb.sheets, *scope_uid) {
                    let mut v = (*nw).clone();
                    v.scope = scope;
                    merged.push(v);
                }
                continue;
            }
            _ => {}
        }
        if let Some(scope) = scope_of_final(&wb.sheets, *scope_uid) {
            let mut v = snap.clone();
            v.scope = scope;
            merged.push(v);
        }
    }
    for (k, nw) in &new_map {
        if old_map.contains_key(k) || snap_keys.contains(k) {
            continue;
        }
        let scope_uid = nw.scope.and_then(|si| new.sheets.get(si)).map(|s| s.uid.get());
        if let Some(scope) = scope_of_final(&wb.sheets, scope_uid) {
            let mut v = (*nw).clone();
            v.scope = scope;
            merged.push(v);
        }
    }
    wb.names = merged;
}

/// Whether two defined names are the same definition: their scope is the same sheet (the lookup
/// maps scope by sheet uid), so the sheet's numeric index is not compared — a sheet reorder
/// renumbers it without being an edit to the name.
fn same_definition(a: &gridcraft_model::DefinedName, b: &gridcraft_model::DefinedName) -> bool {
    a.name.eq_ignore_ascii_case(&b.name) && a.formula == b.formula && a.comment == b.comment && a.hidden == b.hidden
}

/// Whether a peer changed the cell's input. A formula's or Python cell's cached result is not
/// input: only a constant cell's value change counts.
fn cell_input_changed(old: &gridcraft_model::Cell, new: &gridcraft_model::Cell) -> bool {
    if old.formula != new.formula || old.py != new.py {
        return true;
    }
    old.formula.is_none() && old.py.is_none() && new.formula.is_none() && new.py.is_none() && old.value != new.value
}

/// Applies the remote delta of one cell onto the rollback snapshot cell, field by field: each
/// field the peer changed takes the peer's value (even when the group changed the same field),
/// and each field the peer left alone keeps the snapshot's value (so rollback removes the group's
/// edit without undoing the peer's). `style_changed` was decided before the new style id was
/// interned into the snapshot's table.
fn merge_rebased_cell(
    sh: &mut gridcraft_model::Sheet,
    pos: CellRef,
    old: Option<&gridcraft_model::Cell>,
    new: Option<&gridcraft_model::Cell>,
    style_changed: bool,
) {
    // An absent cell is the default cell: the store keeps no blank cell, so a peer that cleared
    // a cell's content or formatting leaves nothing behind. Comparing and merging it as the
    // default keeps the fields the peer did not change (its content) as the snapshot has them.
    let default = gridcraft_model::Cell::default();
    let n = new.unwrap_or(&default);
    match (old, sh.cells.get(pos).cloned()) {
        (Some(o), Some(t)) => {
            let mut v = t;
            if cell_input_changed(o, n) {
                v.value = n.value.clone();
                v.formula = n.formula.clone();
                v.py = n.py.clone();
            }
            if style_changed {
                v.style = n.style;
            }
            sh.cells.set(pos, v);
        }
        (Some(o), None) => {
            // The snapshot had no cell here (the group created one): apply only the remote
            // delta to a blank cell, so rollback removes the group's input but keeps the
            // peer's later content or formatting.
            let mut v = gridcraft_model::Cell::default();
            if cell_input_changed(o, n) {
                v.value = n.value.clone();
                v.formula = n.formula.clone();
                v.py = n.py.clone();
            }
            if style_changed {
                v.style = n.style;
            }
            if !v.is_blank() {
                sh.cells.set(pos, v);
            }
        }
        (None, Some(t)) => {
            // The old workbook had no cell (the group cleared it): treat it as a default cell
            // and apply only the peer's changed fields to the snapshot cell.
            let mut v = t;
            if cell_input_changed(&gridcraft_model::Cell::default(), n) {
                v.value = n.value.clone();
                v.formula = n.formula.clone();
                v.py = n.py.clone();
            }
            if style_changed {
                v.style = n.style;
            }
            sh.cells.set(pos, v);
        }
        (None, None) => {
            // The peer created a cell with no snapshot cell before it: apply only the peer's
            // delta from a default cell.
            let mut v = gridcraft_model::Cell::default();
            if cell_input_changed(&gridcraft_model::Cell::default(), n) {
                v.value = n.value.clone();
                v.formula = n.formula.clone();
                v.py = n.py.clone();
            }
            if style_changed {
                v.style = n.style;
            }
            if !v.is_blank() {
                sh.cells.set(pos, v);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct LineSeg {
    len: u32,
    /// First snapshot row/column index represented by this segment; 0 for group-created lines.
    start: u32,
    group: bool,
}

fn split_segs(segs: &mut Vec<LineSeg>, at: u32) -> usize {
    let mut pos = 0u32;
    for i in 0..segs.len() {
        let len = segs[i].len;
        if at == pos {
            return i;
        }
        if at > pos && at < pos.saturating_add(len) {
            let left = at - pos;
            let right = pos.saturating_add(len) - at;
            let group = segs[i].group;
            let start = segs[i].start;
            segs[i].len = left;
            segs.insert(i + 1, LineSeg { len: right, start: if group { 0 } else { start.saturating_add(left) }, group });
            return i + 1;
        }
        pos = pos.saturating_add(len);
    }
    segs.len()
}

fn normalize_segs(segs: &mut Vec<LineSeg>) {
    let mut out: Vec<LineSeg> = Vec::with_capacity(segs.len());
    for seg in segs.drain(..) {
        if seg.len == 0 {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.group == seg.group
            && (seg.group || last.start.saturating_add(last.len) == seg.start)
        {
            last.len = last.len.saturating_add(seg.len);
        } else {
            out.push(seg);
        }
    }
    *segs = out;
}

fn segs_insert(segs: &mut Vec<LineSeg>, at: u32, count: u32, limit: u32) {
    let i = split_segs(segs, at);
    segs.insert(i, LineSeg { len: count, start: 0, group: true });
    normalize_segs(segs);
    let mut pos = 0u32;
    for seg in segs.iter_mut() {
        if pos >= limit {
            seg.len = 0;
        } else if pos.saturating_add(seg.len) > limit {
            seg.len = limit - pos;
        }
        pos = pos.saturating_add(seg.len);
    }
    normalize_segs(segs);
}

fn segs_delete(segs: &mut Vec<LineSeg>, at: u32, count: u32) {
    let start = split_segs(segs, at);
    let end = split_segs(segs, at.saturating_add(count));
    segs.drain(start..end);
    normalize_segs(segs);
}

fn segs_move(segs: &mut Vec<LineSeg>, at: u32, count: u32, to: u32) {
    let start = split_segs(segs, at);
    let end = split_segs(segs, at.saturating_add(count));
    let block: Vec<LineSeg> = segs.drain(start..end).collect();
    let len: u32 = segs.iter().map(|s| s.len).sum();
    let i = split_segs(segs, to.min(len));
    for (k, seg) in block.into_iter().enumerate() {
        segs.insert(i + k, seg);
    }
    normalize_segs(segs);
}

fn inverse_struct_op(op: &gridcraft_collab::StructOp) -> gridcraft_collab::StructOp {
    if let Some(to) = op.move_to {
        gridcraft_collab::StructOp { at: to, count: op.count, insert: true, move_to: Some(op.at), ..op.clone() }
    } else {
        gridcraft_collab::StructOp { insert: !op.insert, move_to: None, ..op.clone() }
    }
}

#[derive(Clone)]
struct ReplayTrack {
    segs: Vec<LineSeg>,
    template: gridcraft_collab::StructOp,
    had_insert: bool,
}

impl ReplayTrack {
    fn same_sheet_axis(&self, op: &gridcraft_collab::StructOp) -> bool {
        self.template.axis == op.axis
            && if op.sheet_uid != 0 {
                self.template.sheet_uid == op.sheet_uid
            } else {
                self.template.sheet_uid == 0 && self.template.sheet == op.sheet
            }
    }
}

fn group_delete_runs(positions: &[u32]) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < positions.len() {
        let start = positions[i];
        let mut end = start;
        i += 1;
        while i < positions.len() && positions[i] == end.saturating_add(1) {
            end = positions[i];
            i += 1;
        }
        runs.push((start, end - start + 1));
    }
    runs
}

fn mapped_snapshot_runs(origin: u32, len: u32, old_pos: u32, diff: Option<&gridcraft_collab::LineDiff>) -> Vec<(u32, u32, u32)> {
    if diff.is_none_or(|d| d.is_identity()) {
        return vec![(origin, len, old_pos)];
    }
    let Some(diff) = diff else { return vec![(origin, len, old_pos)] };
    let mut out = Vec::new();
    let mut run: Option<(u32, u32, u32)> = None;
    for k in 0..len {
        let Some(n) = diff.map(old_pos.saturating_add(k)) else {
            if let Some(r) = run.take() {
                out.push(r);
            }
            continue;
        };
        match run {
            Some((o, l, s)) if n == s.saturating_add(l) => run = Some((o, l.saturating_add(1), s)),
            Some(r) => {
                out.push(r);
                run = Some((origin.saturating_add(k), 1, n));
            }
            None => run = Some((origin.saturating_add(k), 1, n)),
        }
    }
    if let Some(r) = run {
        out.push(r);
    }
    out
}

fn missing_snapshot_ranges(working: &[(u32, u32, u32)], limit: u32, include_tail: bool) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = working.iter().map(|(origin, len, _)| (*origin, origin.saturating_add(*len))).collect();
    ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in ranges {
        if let Some(last) = merged.last_mut()
            && a <= last.1
        {
            if b > last.1 {
                last.1 = b;
            }
        } else {
            merged.push((a, b));
        }
    }
    let mut missing = Vec::new();
    let mut cur = 0u32;
    for (a, b) in merged {
        if a > cur {
            missing.push((cur, a));
        }
        if b > cur {
            cur = b;
        }
    }
    if include_tail && cur < limit {
        missing.push((cur, limit));
    }
    missing
}

/// Replays the group's published structural ops symbolically with snapshot line identities, then
/// derives the canonical inverse edit from the new replica lines: delete surviving group-created
/// lines, restore snapshot lines the group deleted, and move snapshot lines the group reordered.
/// A missing line diff is the identity mapping. The resulting forward ops are stored in
/// `rollback_struct` so `group_rollback`'s reverse inversion emits the canonical inverse edits.
fn rebase_rollback_struct(g: &mut OpenGroup, old_sheets: &[Arc<gridcraft_model::Sheet>], line_changes: &[gridcraft_collab::SheetLineChange]) {
    let old_rollback = std::mem::take(&mut g.rollback_struct);
    let line_diff = |op: &gridcraft_collab::StructOp| -> Option<&gridcraft_collab::LineDiff> {
        line_changes
            .iter()
            .find(|c| if op.sheet_uid != 0 { c.uid == op.sheet_uid } else { old_sheets.iter().any(|s| s.name == op.sheet && s.uid.get() == c.uid) })
            .map(|c| match op.axis {
                gridcraft_collab::Axis::Rows => &c.rows,
                gridcraft_collab::Axis::Cols => &c.cols,
            })
    };
    let mut tracks: Vec<ReplayTrack> = Vec::new();
    for op in &old_rollback {
        let is_rows = op.axis == gridcraft_collab::Axis::Rows;
        let limit = if is_rows { gridcraft_core::MAX_ROWS } else { gridcraft_core::MAX_COLS };
        let idx = match tracks.iter().position(|t| t.same_sheet_axis(op)) {
            Some(i) => i,
            None => {
                tracks.push(ReplayTrack { segs: vec![LineSeg { len: limit, start: 0, group: false }], template: op.clone(), had_insert: false });
                tracks.len() - 1
            }
        };
        let track = &mut tracks[idx];
        if let Some(to) = op.move_to {
            segs_move(&mut track.segs, op.at, op.count, to);
        } else if op.insert {
            track.had_insert = true;
            segs_insert(&mut track.segs, op.at, op.count, limit);
        } else {
            segs_delete(&mut track.segs, op.at, op.count);
        }
    }
    let mut adjusted = Vec::new();
    for track in tracks {
        let diff = line_diff(&track.template);
        let map_pos = |p: u32| -> Option<u32> {
            match diff {
                Some(d) => d.map(p),
                None => Some(p),
            }
        };
        let template = &track.template;
        let limit = if template.axis == gridcraft_collab::Axis::Rows { gridcraft_core::MAX_ROWS } else { gridcraft_core::MAX_COLS };
        let mut group_positions = Vec::new();
        let mut surviving = Vec::new();
        let mut pos = 0u32;
        for seg in &track.segs {
            if seg.group {
                for k in 0..seg.len {
                    if let Some(n) = pos.checked_add(k).and_then(map_pos) {
                        group_positions.push(n);
                    }
                }
            } else {
                surviving.push((seg.start, seg.len, pos));
            }
            pos = pos.saturating_add(seg.len);
        }
        group_positions.sort_unstable();
        group_positions.dedup();
        let mut desired = Vec::new();
        for (start, count) in group_delete_runs(&group_positions).into_iter().rev() {
            desired.push(gridcraft_collab::StructOp { at: start, count, insert: false, move_to: None, ..template.clone() });
        }
        let group_missing = missing_snapshot_ranges(&surviving, limit, !track.had_insert);
        let mut working: Vec<(u32, u32, u32)> = Vec::new();
        for (origin, len, old_pos) in surviving {
            for (run_origin, run_len, mapped) in mapped_snapshot_runs(origin, len, old_pos, diff) {
                let removed_before = group_positions.iter().filter(|g| **g < mapped).count() as u32;
                working.push((run_origin, run_len, mapped.saturating_sub(removed_before)));
            }
        }
        let mut i = 0;
        while i < working.len() {
            let mut j = i;
            for k in (i + 1)..working.len() {
                if working[k].0 < working[j].0 {
                    j = k;
                }
            }
            if j != i {
                let src = working[j].2;
                let dst = working[i].2;
                let len = working[j].1;
                if src > dst {
                    desired.push(gridcraft_collab::StructOp { at: src, count: len, insert: true, move_to: Some(dst), ..template.clone() });
                    let moved = working.remove(j);
                    for seg in working.iter_mut().take(j).skip(i) {
                        seg.2 = seg.2.saturating_add(len);
                    }
                    working.insert(i, (moved.0, moved.1, dst));
                }
            }
            i += 1;
        }
        let mut restores = Vec::new();
        for (a, b) in group_missing {
            let count = b - a;
            let at = working
                .iter()
                .find(|(origin, _, _)| *origin > a)
                .map(|(_, _, pos)| *pos)
                .or_else(|| working.last().map(|(_, len, pos)| pos.saturating_add(*len)))
                .unwrap_or(0);
            restores.push((at, count));
        }
        restores.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
        for (at, count) in restores {
            desired.push(gridcraft_collab::StructOp { at, count, insert: true, move_to: None, ..template.clone() });
        }
        for op in desired.iter().rev() {
            adjusted.push(inverse_struct_op(op));
        }
    }
    g.rollback_struct = adjusted;
}

fn rebase_open_groups(
    groups: &mut [OpenGroup],
    doc: u64,
    old: &Arc<Workbook>,
    new: &Arc<Workbook>,
    line_changes: &[gridcraft_collab::SheetLineChange],
) {
    // A peer's sheet rename rewrote the formulas that named the sheet. Apply the same rename to
    // comparisons and to the snapshot, so a rename-only rewrite is not a content edit and the
    // rollback keeps references that still name the sheet.
    let renames: Vec<(String, String)> = old
        .sheets
        .iter()
        .filter_map(|os| {
            let ns = new.sheets.iter().find(|n| n.uid.get() == os.uid.get())?;
            (os.name != ns.name).then(|| (os.name.clone(), ns.name.clone()))
        })
        .collect();
    // Per sheet, the insert/delete edits its remote line change implies (for formula refs).
    let sheet_edits: Vec<(u64, String, Vec<gridcraft_formula::adjust::Edit>)> = old
        .sheets
        .iter()
        .filter_map(|sh| {
            let c = line_changes.iter().find(|c| c.uid == sh.uid.get())?;
            let mut es = Vec::new();
            if let Some(e) = line_formula_edit(&c.rows, gridcraft_formula::adjust::Axis::Rows) {
                es.push(e);
            }
            if let Some(e) = line_formula_edit(&c.cols, gridcraft_formula::adjust::Axis::Cols) {
                es.push(e);
            }
            (!es.is_empty()).then(|| (sh.uid.get(), sh.name.clone(), es))
        })
        .collect();
    for g in groups.iter_mut().filter(|g| g.doc == doc) {
        // Keep the group's published structural ops in the replica's current coordinates: a
        // remote line change while the group is open moves the lines its inverse must target.
        rebase_rollback_struct(g, &old.sheets, line_changes);
        let mut wb = (*g.wb).clone();
        if !renames.is_empty() {
            wb.rewrite_references(&|_, e| gridcraft_formula::adjust::rename_sheets(e, &renames));
        }
        let interned = |wb: &mut Workbook, new: &Workbook, cell: &gridcraft_model::Cell| wb.styles.intern(new.styles.get(cell.style).clone());
        for os in &old.sheets {
            let Some(ns) = new.sheets.iter().find(|n| n.uid.get() == os.uid.get()).or_else(|| new.sheets.iter().find(|n| n.name == os.name)) else {
                continue;
            };
            if Arc::ptr_eq(os, ns) && os.name == ns.name {
                continue;
            }
            let Some(ti) =
                wb.sheets.iter().position(|sh| sh.uid.get() == os.uid.get()).or_else(|| wb.sheets.iter().position(|sh| sh.name == os.name))
            else {
                continue;
            };
            // Remote row/column changes move positions: compare the old sheet through the
            // same identity map, so a group's own edit is not copied into the snapshot.
            let change = line_changes.iter().find(|c| c.uid == os.uid.get());
            let own_edits: Vec<gridcraft_formula::adjust::Edit> =
                sheet_edits.iter().find(|(uid, _, _)| *uid == os.uid.get()).map(|(_, _, e)| e.clone()).unwrap_or_default();
            let foreign: Vec<(String, gridcraft_formula::adjust::Edit)> = sheet_edits
                .iter()
                .filter(|(uid, _, _)| *uid != os.uid.get())
                .flat_map(|(_, name, es)| es.iter().cloned().map(move |e| (name.clone(), e)))
                .collect();
            let os_mapped = if change.is_some() || !foreign.is_empty() {
                let mut sh = (**os).clone();
                if let Some(c) = change {
                    let r = AxisRemap {
                        diff: Some(&c.rows),
                        local: &[],
                        rollback: &[],
                        uid: c.uid,
                        sheet: &os.name,
                        axis: gridcraft_collab::Axis::Rows,
                        compose_local: false,
                    };
                    let cl = AxisRemap {
                        diff: Some(&c.cols),
                        local: &[],
                        rollback: &[],
                        uid: c.uid,
                        sheet: &os.name,
                        axis: gridcraft_collab::Axis::Cols,
                        compose_local: false,
                    };
                    remap_sheet_lines(&mut sh, &r, &cl, &os.name, &own_edits);
                }
                for (target, ed) in &foreign {
                    adjust_sheet_formulas(&mut sh, &os.name, target, ed);
                }
                Some(sh)
            } else {
                None
            };
            let base_os: &gridcraft_model::Sheet = os_mapped.as_ref().unwrap_or(os.as_ref());
            // The old sheet's formulas still name the sheet the peer renamed: rename them too so
            // the comparison with `ns` sees the peer's rewrite as unchanged.
            let os_named = (!renames.is_empty()).then(|| {
                let mut sh = base_os.clone();
                rename_sheet_formulas(&mut sh, &renames);
                sh
            });
            let os_eff: &gridcraft_model::Sheet = os_named.as_ref().unwrap_or(base_os);
            let local_struct = g.local_struct.clone();
            let rollback_struct = g.rollback_struct.clone();
            // A formula's cached result is not content the group owns: comparing cells without it
            // avoids copying the group's own formula back into the rollback snapshot. Styles are
            // compared by their contents through the old and new tables before interning.
            let changes: Vec<(CellRef, Option<gridcraft_model::Cell>, bool)> = os_eff
                .cells
                .diff(&ns.cells)
                .into_iter()
                .filter_map(|c| {
                    let (before, after) = (os_eff.cells.get(c), ns.cells.get(c));
                    // A cell the peer removed is the default cell, whose style is the default.
                    let style_changed = match (before, after) {
                        (Some(o), Some(n)) => old.styles.get(o.style) != new.styles.get(n.style),
                        (Some(o), None) => old.styles.get(o.style) != new.styles.get(gridcraft_model::StyleId::DEFAULT),
                        (None, Some(n)) => old.styles.get(gridcraft_model::StyleId::DEFAULT) != new.styles.get(n.style),
                        (None, None) => false,
                    };
                    let same = match (before, after) {
                        (Some(o), Some(n)) => !cell_input_changed(o, n) && !style_changed,
                        (Some(o), None) => !cell_input_changed(o, &gridcraft_model::Cell::default()) && !style_changed,
                        (None, None) => true,
                        (None, Some(_)) => false,
                    };
                    (!same).then(|| {
                        let cell = after.cloned().map(|mut cell| {
                            cell.style = interned(&mut wb, new, &cell);
                            cell
                        });
                        (c, cell, style_changed)
                    })
                })
                .collect();
            let (sheets, styles) = (&mut wb.sheets, &mut wb.styles);
            let target = Arc::make_mut(&mut sheets[ti]);
            if let Some(c) = change {
                // The snapshot predates the group's own flushed structural ops: map it through
                // the local ops, the remote change, then the inverse of the rebased rollback ops.
                let r = AxisRemap {
                    diff: Some(&c.rows),
                    local: &local_struct,
                    rollback: &rollback_struct,
                    uid: c.uid,
                    sheet: &os.name,
                    axis: gridcraft_collab::Axis::Rows,
                    compose_local: true,
                };
                let cl = AxisRemap {
                    diff: Some(&c.cols),
                    local: &local_struct,
                    rollback: &rollback_struct,
                    uid: c.uid,
                    sheet: &os.name,
                    axis: gridcraft_collab::Axis::Cols,
                    compose_local: true,
                };
                remap_sheet_lines(target, &r, &cl, &os.name, &own_edits);
            }
            for (target_sheet, ed) in &foreign {
                adjust_sheet_formulas(target, &os.name, target_sheet, ed);
            }
            let uid = os.uid.get();
            let sheet_name = os.name.as_str();
            let map_row = |p: u32| apply_local_struct(&rollback_struct, uid, sheet_name, gridcraft_collab::Axis::Rows, p, true);
            let map_col = |p: u32| apply_local_struct(&rollback_struct, uid, sheet_name, gridcraft_collab::Axis::Cols, p, true);
            rebase_sheet_properties(target, os_eff, ns, &old.styles, &new.styles, styles, &map_row, &map_col);
            target.name = ns.name.clone();
            let formula_edits = rollback_formula_edits_by_sheet(&rollback_struct, &new.sheets);
            for (c, mut ns_cell, style_changed) in changes {
                let rows = apply_local_struct(&rollback_struct, os.uid.get(), &os.name, gridcraft_collab::Axis::Rows, c.row, true);
                let cols = apply_local_struct(&rollback_struct, os.uid.get(), &os.name, gridcraft_collab::Axis::Cols, c.col, true);
                let (Some(row), Some(col)) = (rows, cols) else { continue };
                let mut old_cell = os_eff.cells.get(c).cloned();
                for (target_sheet, edits) in &formula_edits {
                    if let Some(cell) = old_cell.as_mut() {
                        apply_rollback_formula_edits(cell, &ns.name, target_sheet, edits);
                    }
                    if let Some(cell) = ns_cell.as_mut() {
                        apply_rollback_formula_edits(cell, &ns.name, target_sheet, edits);
                    }
                }
                merge_rebased_cell(target, CellRef::new(row, col), old_cell.as_ref(), ns_cell.as_ref(), style_changed);
            }
        }
        // Capture the snapshot's defined names and the sheet uid each scope points at before any
        // membership change or reorder.
        let snap_names: Vec<(gridcraft_model::DefinedName, Option<u64>)> =
            wb.names.iter().map(|n| (n.clone(), n.scope.and_then(|si| wb.sheets.get(si).map(|sh| sh.uid.get())))).collect();
        let snap_keys: std::collections::HashSet<(String, Option<u64>)> =
            snap_names.iter().map(|(n, uid)| (n.name.to_ascii_lowercase(), *uid)).collect();
        // Apply only the sheets whose room membership changed between `old` and `new`; local
        // group insertions and deletions in the snapshot must stay reversible by the rollback.
        let removed: Vec<u64> = old.sheets.iter().filter(|os| !new.sheets.iter().any(|n| n.uid.get() == os.uid.get())).map(|s| s.uid.get()).collect();
        if !removed.is_empty() {
            wb.sheets.retain(|sh| !removed.contains(&sh.uid.get()));
        }
        for ns in &new.sheets {
            if old.sheets.iter().any(|os| os.uid.get() == ns.uid.get()) {
                continue;
            }
            let mut sh = (**ns).clone();
            let cells: Vec<(CellRef, gridcraft_model::Cell)> = sh.cells.iter().map(|(p, c)| (p, c.clone())).collect();
            for (pos, mut cell) in cells {
                cell.style = interned(&mut wb, new, &cell);
                sh.cells.set(pos, cell);
            }
            let mut cols = sh.cols;
            remap_line_styles(&mut cols, &new.styles, &mut wb.styles);
            sh.cols = cols;
            let mut rows = sh.rows;
            remap_line_styles(&mut rows, &new.styles, &mut wb.styles);
            sh.rows = rows;
            wb.sheets.push(Arc::new(sh));
        }
        // Reconcile the snapshot's sheet order with the peer's only when the remote order
        // differs, keeping sheets whose membership did not change and the rollback must restore.
        let remote_order: Vec<u64> = old.sheets.iter().map(|s| s.uid.get()).collect();
        let new_order: Vec<u64> = new.sheets.iter().map(|s| s.uid.get()).collect();
        if remote_order != new_order {
            let mut ordered: Vec<Arc<gridcraft_model::Sheet>> = Vec::new();
            for ns in &new.sheets {
                if let Some(sh) = wb.sheets.iter().find(|sh| sh.uid.get() == ns.uid.get()) {
                    ordered.push(sh.clone());
                }
            }
            for sh in &wb.sheets {
                if !ordered.iter().any(|o| o.uid.get() == sh.uid.get()) {
                    ordered.push(sh.clone());
                }
            }
            wb.sheets = ordered;
        }
        // A rollback snapshot must always keep a visible worksheet: if the peer's deletion
        // removed the snapshot's last visible sheet, bring in the current visible sheet.
        if !wb.sheets.iter().any(|s| s.visibility == gridcraft_model::Visibility::Visible)
            && let Some(ns) = new.sheets.iter().find(|n| n.visibility == gridcraft_model::Visibility::Visible)
        {
            if let Some(existing) = wb.sheets.iter_mut().find(|sh| sh.uid.get() == ns.uid.get()) {
                Arc::make_mut(existing).visibility = gridcraft_model::Visibility::Visible;
            } else {
                let mut sh = (**ns).clone();
                let cells: Vec<(CellRef, gridcraft_model::Cell)> = sh.cells.iter().map(|(p, c)| (p, c.clone())).collect();
                for (pos, mut cell) in cells {
                    cell.style = interned(&mut wb, new, &cell);
                    sh.cells.set(pos, cell);
                }
                let mut cols = sh.cols;
                remap_line_styles(&mut cols, &new.styles, &mut wb.styles);
                sh.cols = cols;
                let mut rows = sh.rows;
                remap_line_styles(&mut rows, &new.styles, &mut wb.styles);
                sh.rows = rows;
                wb.sheets.push(Arc::new(sh));
            }
        }
        if !wb.sheets.is_empty() {
            wb.active_sheet.set(wb.active_sheet.get().min(wb.sheets.len() - 1));
        }
        merge_rebase_names(&mut wb, old, new, &renames, &snap_names, &snap_keys);
        if old.chat != new.chat {
            let chat = rebase_chat_snapshot(&g.wb.chat, &old.chat, &new.chat);
            wb.chat = Arc::new(chat);
        }
        g.wb = Arc::new(wb);
    }
}

/// Three-way merges sheet properties from `os`→`ns` into the rollback snapshot `target`, keeping
/// properties the group changed from `old` locally.
fn remap_line_styles(
    lines: &mut std::collections::BTreeMap<u32, gridcraft_model::LineInfo>,
    from: &gridcraft_model::StyleTable,
    to: &mut gridcraft_model::StyleTable,
) {
    for li in lines.values_mut() {
        if let Some(id) = li.style {
            let st = from.get(id).clone();
            li.style = Some(to.intern(st));
        }
    }
}

/// Applies the fields that changed between `ov` and `nv` to `base`, comparing styles by their
/// contents through the old and new style tables and interning an actually changed style into
/// the snapshot's table.
fn merge_line_delta(
    base: &mut gridcraft_model::LineInfo,
    ov: &gridcraft_model::LineInfo,
    nv: &gridcraft_model::LineInfo,
    old_styles: &gridcraft_model::StyleTable,
    new_styles: &gridcraft_model::StyleTable,
    to: &mut gridcraft_model::StyleTable,
) {
    if ov.size != nv.size {
        base.size = nv.size;
    }
    if ov.hidden != nv.hidden {
        base.hidden = nv.hidden;
    }
    if ov.outline != nv.outline {
        base.outline = nv.outline;
    }
    if ov.collapsed != nv.collapsed {
        base.collapsed = nv.collapsed;
    }
    if ov.custom != nv.custom {
        base.custom = nv.custom;
    }
    let style_changed = match (ov.style, nv.style) {
        (None, None) => false,
        (Some(o), Some(n)) => old_styles.get(o) != new_styles.get(n),
        _ => true,
    };
    if style_changed {
        base.style = nv.style.map(|id| {
            let st = new_styles.get(id).clone();
            to.intern(st)
        });
    }
}

/// Merges `old`→`new` line-map changes into `target` entry by entry, applying each field the
/// peer changed (even when the group changed the same field) and keeping snapshot fields the
/// peer left alone.
fn merge_line_map(
    target: &mut std::collections::BTreeMap<u32, gridcraft_model::LineInfo>,
    os: &std::collections::BTreeMap<u32, gridcraft_model::LineInfo>,
    ns: &std::collections::BTreeMap<u32, gridcraft_model::LineInfo>,
    old_styles: &gridcraft_model::StyleTable,
    new_styles: &gridcraft_model::StyleTable,
    to: &mut gridcraft_model::StyleTable,
    map: &dyn Fn(u32) -> Option<u32>,
) {
    for (k, nv) in ns {
        // The peer's positions are in the live coordinates; the snapshot keeps the group's own
        // (pre-rollback) coordinates, so a surviving line lands where rollback restores it.
        let Some(tk) = map(*k) else { continue };
        match (os.get(k), target.get(&tk).copied()) {
            (None, _) => {
                // The peer added the line's properties: apply the addition to the snapshot.
                let mut v = *nv;
                v.style = nv.style.map(|id| {
                    let st = new_styles.get(id).clone();
                    to.intern(st)
                });
                target.insert(tk, v);
            }
            (Some(ov), None) => {
                // The snapshot had no entry (the group added it): start from default properties
                // and apply only what the peer changed, so rollback removes the group's own
                // height/custom changes while keeping e.g. the peer's hidden state.
                let mut v = gridcraft_model::LineInfo::default();
                merge_line_delta(&mut v, ov, nv, old_styles, new_styles, to);
                if v != gridcraft_model::LineInfo::default() {
                    target.insert(tk, v);
                }
            }
            (Some(ov), Some(tv)) => {
                let mut v = tv;
                merge_line_delta(&mut v, ov, nv, old_styles, new_styles, to);
                if v != tv {
                    target.insert(tk, v);
                }
            }
        }
    }
    for k in os.keys() {
        if !ns.contains_key(k)
            && let Some(tk) = map(*k)
        {
            // The peer deleted the line's properties: rollback keeps that deletion.
            target.remove(&tk);
        }
    }
}

/// Three-way merges a cell-attached map (comments, hyperlinks, cell pictures) whose keys are
/// live cell positions, writing at the snapshot's coordinates. The peer's edit on a surviving
/// cell lands on the cell rollback restores it to.
fn merge_cell_map<V: Clone + PartialEq>(
    target: &mut std::collections::BTreeMap<CellRef, V>,
    os: &std::collections::BTreeMap<CellRef, V>,
    ns: &std::collections::BTreeMap<CellRef, V>,
    map: &dyn Fn(CellRef) -> Option<CellRef>,
) {
    for (k, nv) in ns {
        let Some(tk) = map(*k) else { continue };
        match os.get(k) {
            Some(ov) if ov == nv => {}
            _ => {
                target.insert(tk, nv.clone());
            }
        }
    }
    for k in os.keys() {
        if !ns.contains_key(k)
            && let Some(tk) = map(*k)
        {
            target.remove(&tk);
        }
    }
}

fn subtract_range(a: &gridcraft_core::RangeRef, b: &gridcraft_core::RangeRef) -> Vec<gridcraft_core::RangeRef> {
    let Some(inter) = a.intersection(b) else { return vec![*a] };
    let mut out = Vec::new();
    if a.start.row < inter.start.row {
        out.push(gridcraft_core::RangeRef::new(CellRef::new(a.start.row, a.start.col), CellRef::new(inter.start.row - 1, a.end.col)));
    }
    if inter.end.row < a.end.row {
        out.push(gridcraft_core::RangeRef::new(CellRef::new(inter.end.row + 1, a.start.col), CellRef::new(a.end.row, a.end.col)));
    }
    if a.start.col < inter.start.col {
        out.push(gridcraft_core::RangeRef::new(CellRef::new(inter.start.row, a.start.col), CellRef::new(inter.end.row, inter.start.col - 1)));
    }
    if inter.end.col < a.end.col {
        out.push(gridcraft_core::RangeRef::new(CellRef::new(inter.start.row, inter.end.col + 1), CellRef::new(inter.end.row, a.end.col)));
    }
    out
}

fn subtract_ranges(ranges: &[gridcraft_core::RangeRef], cut: &[gridcraft_core::RangeRef]) -> Vec<gridcraft_core::RangeRef> {
    let mut out = ranges.to_vec();
    for c in cut {
        out = out.iter().flat_map(|r| subtract_range(r, c)).collect();
    }
    out
}

fn merge_validations(target: &mut Vec<gridcraft_model::Validation>, old: &[gridcraft_model::Validation], new: &[gridcraft_model::Validation]) {
    let mut deltas: Vec<(&[gridcraft_core::RangeRef], Option<&gridcraft_model::Validation>)> = Vec::new();
    for o in old {
        if !new.iter().any(|n| n.ranges == o.ranges) {
            deltas.push((&o.ranges, None));
        }
    }
    for n in new {
        match old.iter().find(|o| o.ranges == n.ranges) {
            Some(o) if o == n => {}
            _ => deltas.push((&n.ranges, Some(n))),
        }
    }
    for (cut, rule) in deltas {
        for t in target.iter_mut() {
            let before = gridcraft_core::RangeRef::top_left(&t.ranges);
            let remaining = subtract_ranges(&t.ranges, cut);
            if remaining != t.ranges {
                if let (Some(from), Some(to)) = (before, gridcraft_core::RangeRef::top_left(&remaining))
                    && from != to
                {
                    for f in t.formulas_mut() {
                        *f = crate::cmd::data::move_rule_formula(f, from, to);
                    }
                }
                t.ranges = remaining;
            }
        }
        target.retain(|t| !t.ranges.is_empty());
        if let Some(rule) = rule {
            target.push(rule.clone());
        }
    }
}

fn merge_keyed<T: Clone + PartialEq, K: PartialEq>(target: &mut Vec<T>, old: &[T], new: &[T], key: impl Fn(&T) -> K) {
    for o in old {
        let k = key(o);
        match new.iter().find(|n| key(n) == k) {
            None => {
                if let Some(i) = target.iter().position(|t| key(t) == k) {
                    target.remove(i);
                }
            }
            Some(n) if n != o => {
                if let Some(t) = target.iter_mut().find(|t| key(t) == k) {
                    *t = n.clone();
                }
            }
            _ => {}
        }
    }
    for n in new {
        let k = key(n);
        if old.iter().any(|o| key(o) == k) {
            continue;
        }
        if let Some(t) = target.iter_mut().find(|t| key(t) == k) {
            *t = n.clone();
        } else {
            target.push(n.clone());
        }
    }
}

fn merge_prop<T: PartialEq + Clone>(target: &mut T, old: &T, new: &T) {
    if old != new {
        *target = new.clone();
    }
}

#[allow(clippy::too_many_arguments)]
fn rebase_sheet_properties(
    target: &mut gridcraft_model::Sheet,
    os: &gridcraft_model::Sheet,
    ns: &gridcraft_model::Sheet,
    old_styles: &gridcraft_model::StyleTable,
    new_styles: &gridcraft_model::StyleTable,
    to: &mut gridcraft_model::StyleTable,
    map_row: &dyn Fn(u32) -> Option<u32>,
    map_col: &dyn Fn(u32) -> Option<u32>,
) {
    merge_prop(&mut target.tab_color, &os.tab_color, &ns.tab_color);
    merge_prop(&mut target.visibility, &os.visibility, &ns.visibility);
    merge_prop(&mut target.show_gridlines, &os.show_gridlines, &ns.show_gridlines);
    merge_prop(&mut target.show_headings, &os.show_headings, &ns.show_headings);
    merge_prop(&mut target.show_formulas, &os.show_formulas, &ns.show_formulas);
    merge_prop(&mut target.show_zeros, &os.show_zeros, &ns.show_zeros);
    merge_prop(&mut target.show_outline_symbols, &os.show_outline_symbols, &ns.show_outline_symbols);
    merge_prop(&mut target.summary_below, &os.summary_below, &ns.summary_below);
    merge_prop(&mut target.summary_right, &os.summary_right, &ns.summary_right);
    merge_prop(&mut target.right_to_left, &os.right_to_left, &ns.right_to_left);
    merge_prop(&mut target.zoom, &os.zoom, &ns.zoom);
    merge_prop(&mut target.freeze, &os.freeze, &ns.freeze);
    merge_prop(&mut target.default_col_width, &os.default_col_width, &ns.default_col_width);
    merge_prop(&mut target.default_row_height, &os.default_row_height, &ns.default_row_height);
    merge_prop(&mut target.print, &os.print, &ns.print);
    merge_prop(&mut target.view, &os.view, &ns.view);
    merge_prop(&mut target.view_active, &os.view_active, &ns.view_active);
    merge_prop(&mut target.view_top_left, &os.view_top_left, &ns.view_top_left);
    merge_keyed(&mut target.merges, &os.merges, &ns.merges, |m| *m);
    merge_prop(&mut target.protection, &os.protection, &ns.protection);
    merge_keyed(&mut target.cond_formats, &os.cond_formats, &ns.cond_formats, |c| c.priority);
    merge_validations(&mut target.validations, &os.validations, &ns.validations);
    merge_keyed(&mut target.tables, &os.tables, &ns.tables, |t| t.id);
    let map_cell = |c: CellRef| -> Option<CellRef> { Some(CellRef::new(map_row(c.row)?, map_col(c.col)?)) };
    merge_cell_map(&mut target.comments, &os.comments, &ns.comments, &map_cell);
    merge_cell_map(&mut target.hyperlinks, &os.hyperlinks, &ns.hyperlinks, &map_cell);
    merge_cell_map(&mut target.cell_pictures, &os.cell_pictures, &ns.cell_pictures, &map_cell);
    merge_keyed(&mut target.charts, &os.charts, &ns.charts, |c| c.id);
    merge_keyed(&mut target.images, &os.images, &ns.images, |i| i.id);
    merge_keyed(&mut target.shapes, &os.shapes, &ns.shapes, |s| s.id);
    merge_keyed(&mut target.sparklines, &os.sparklines, &ns.sparklines, |s| s.cell);
    merge_keyed(&mut target.slicers, &os.slicers, &ns.slicers, |s| s.id);
    merge_keyed(&mut target.controls, &os.controls, &ns.controls, |c| c.id);
    merge_keyed(&mut target.pivots, &os.pivots, &ns.pivots, |p| p.id);
    merge_keyed(&mut target.edit_ranges, &os.edit_ranges, &ns.edit_ranges, |e| e.title.clone());
    merge_prop(&mut target.autofilter, &os.autofilter, &ns.autofilter);
    merge_line_map(&mut target.cols, &os.cols, &ns.cols, old_styles, new_styles, to, map_col);
    merge_line_map(&mut target.rows, &os.rows, &ns.rows, old_styles, new_styles, to, map_row);
}

/// The formulas of `sh` with the peer's sheet renames applied, as the peer's rename command
/// rewrote them (a rename is not a content edit to the cells it rewrote).
fn rename_sheet_formulas(sh: &mut gridcraft_model::Sheet, renames: &[(String, String)]) {
    if renames.is_empty() {
        return;
    }
    let positions: Vec<CellRef> = sh.cells.iter().filter(|(_, c)| c.formula.is_some()).map(|(p, _)| p).collect();
    for p in positions {
        let Some(mut cell) = sh.cells.get(p).cloned() else { continue };
        let Some(f) = cell.formula.as_ref() else { continue };
        let parsed = match f.expr.clone() {
            Some(e) => e,
            None => match gridcraft_formula::parse(f.text.trim_start_matches('=')) {
                Ok(e) => Arc::new(e),
                Err(_) => continue,
            },
        };
        let e = (*parsed).clone();
        let next = gridcraft_formula::adjust::rename_sheets(e.clone(), renames);
        if next == e {
            continue;
        }
        let e = next;
        let text = if f.text.starts_with('=') { format!("={}", gridcraft_formula::print(&e)) } else { gridcraft_formula::print(&e) };
        let mut rewritten = (**f).clone();
        rewritten.text = text;
        rewritten.expr = Some(Arc::new(e));
        cell.formula = Some(Arc::new(rewritten));
        sh.cells.set(p, cell);
    }
}

/// Applies only the remote chat changes between `old` and `new` to a rollback snapshot, preserving
/// the snapshot's own (pre-group) messages and dropping the group's own chat changes.
fn rebase_chat_snapshot(snapshot: &gridcraft_model::Chat, old: &gridcraft_model::Chat, new: &gridcraft_model::Chat) -> gridcraft_model::Chat {
    let mut chat = snapshot.clone();
    if old.cleared_at != new.cleared_at {
        chat.cleared_at = new.cleared_at;
        if let Some(at) = new.cleared_at {
            // A remote clear drops the snapshot's older messages even when the group's local clear
            // has already emptied `old.messages`.
            chat.messages.retain(|m| m.at > at);
        }
    }
    chat.messages.retain(|m| !(old.get(&m.id).is_some() && new.get(&m.id).is_none()));
    for m in &new.messages {
        match old.get(&m.id) {
            None => {
                if chat.get(&m.id).is_none() {
                    chat.messages.push(m.clone());
                }
            }
            Some(prev) if prev != m => {
                if let Some(slot) = chat.messages.iter_mut().find(|x| x.id == m.id) {
                    *slot = m.clone();
                }
            }
            _ => {}
        }
    }
    chat
}

/// An open undo group: what runs on `doc` until it ends becomes one undo step.
#[derive(Clone, Debug)]
struct OpenGroup {
    id: u64,
    doc: u64,
    label: String,
    /// Undo depth when the group began; the group's own steps are cut back to it.
    start: usize,
    wb: Arc<Workbook>,
    selection: Selection,
    /// The redo stack when the group began (a rollback puts it back).
    redo: Vec<HistoryEntry>,
    /// Where the recording was when the group began (`None` when nothing was recording): a
    /// rollback takes back the steps recorded since, as it takes back their edits.
    recorded: Option<(u64, u64)>,
    /// The collaboration log's length when the group began: a rollback removes the structural
    /// ops the group's edits logged, or the replica would apply inserts for lines the workbook
    /// no longer has.
    struct_ops: usize,
    /// Structural operations this group has already published to the replica (they survive a
    /// flush so rollback can publish their inverse and rebase can compose the identity map).
    local_struct: Vec<gridcraft_collab::StructOp>,
    /// The same operations with their positions moved through remote line changes seen while
    /// the group was open: rollback publishes their inverse in the current replica coordinates.
    rollback_struct: Vec<gridcraft_collab::StructOp>,
}

/// Where the last [`Session::group_end`] or [`Session::group_rollback`] left its document: the
/// workbook and selection it ended at, the undo length then, and whether it made a step. A
/// command that ended the group tells its own later changes from the group's step by it, and
/// keeps the group's name only when the group's step is exactly its own (the entry holds the
/// workbook the step started from). Dropped when the outermost command finishes, so it keeps no
/// workbook alive between commands.
#[derive(Debug)]
struct GroupStep {
    doc: u64,
    after: Arc<Workbook>,
    selection: Selection,
    len: usize,
    stepped: bool,
}

/// The clipboard: a block of cells (with formulas and styles) or marching-ants reference.
#[derive(Clone, Debug)]
pub struct Clipboard {
    /// Source workbook snapshot, sheet and range.
    pub wb: Arc<Workbook>,
    pub sheet: usize,
    pub range: RangeRef,
    /// The range as copied, before whole rows/columns were trimmed to the used range
    /// (Insert Copied Cells inserts whole lines for a row or column copy).
    pub selected: RangeRef,
    pub cut: bool,
    /// Document uid of the source (a cut only moves within the same workbook).
    pub doc_uid: u64,
    /// Plain text (tab-separated) for the system clipboard.
    pub text: String,
    /// A multi-area copy: the areas as selected (for the marquee). `wb` then holds them slid
    /// together into one block at `range`. Empty for a single-range copy.
    pub areas: Vec<RangeRef>,
    /// Trust of the source document: pasting content from a file someone else made carries it.
    pub trust: Trust,
}

/// Whether a document's active content (macros) may run without asking the person first. There
/// is no default: whoever makes a document says where it came from ([`DocState::new`]), so a new
/// way of building one from bytes can't come out trusted by omission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Trust {
    /// Made in this session: a new workbook or a sample.
    Local,
    /// Opened from a file, or holding content pasted from one: active content asks before it
    /// runs.
    FromFile,
}

impl Trust {
    /// Whether active content may run without asking.
    pub fn allows_code(self) -> bool {
        self == Trust::Local
    }

    /// The trust of a document after it receives content from a document with trust `source`:
    /// content from an untrusted file leaves the receiver untrusted.
    pub fn receive(self, source: Trust) -> Trust {
        if source == Trust::FromFile { Trust::FromFile } else { self }
    }
}

/// In-cell edit mode as shown in the status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum Mode {
    #[default]
    Ready,
    Enter,
    Edit,
    Point,
}

#[derive(Clone, Debug)]
pub struct DocState {
    pub wb: Arc<Workbook>,
    pub calc: Calc,
    pub selection: Selection,
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    pub path: Option<String>,
    pub saved: Arc<Workbook>,
    /// The workbook snapshot a file export produced (name and snapshot): a host receipt marks
    /// that snapshot saved, so edits made after the export stay unsaved.
    pub exported: Option<(String, Arc<Workbook>)>,
    pub revision: u64,
    /// Identifies this open workbook for the rest of the session: it never changes while the
    /// workbook is open (saving, renaming, reordering) and is never reused for another one.
    pub uid: u64,
    pub title: String,
    /// Per-sheet selection memory.
    pub sheet_selections: Vec<Selection>,
    /// Allow Edit Ranges unlocked with their password in this session: (sheet name, title).
    pub unlocked_ranges: Vec<(String, String)>,
    /// The format `path`'s content was recognised as when its extension doesn't name one (an
    /// XLSX called `budget.dat`): Save writes it back in that format.
    pub content_kind: Option<io::FileKind>,
    /// The file a read-only open came from (`readOnly` on a workbook with a password to modify).
    /// Save never writes over it, so the reservation holds; Save As to another file still works.
    pub read_only_source: Option<String>,
    /// The file this workbook was opened from, even when it has no save path of its own
    /// (read-only, encrypted, imported): its name is what `documentOpened` and plugin
    /// `functions/call`'s `document` carry, so the two agree for the first calculation.
    pub open_source: Option<String>,
    /// Whether the scripts stored in this workbook may run (`automate.runScript`). A workbook
    /// that arrives already carrying scripts (opened from a file) starts untrusted until the
    /// user trusts it in this session (`automate.trustScripts`); one with no scripts starts
    /// trusted, since any script it gains later was written here.
    pub scripts_trusted: bool,
    /// Where the workbook's content came from: whether its active content may run without
    /// asking. Unlike `scripts_trusted`, this is provenance, not consent: it is set when the
    /// workbook is opened from a file, carried by content pasted from such a workbook, and never
    /// changed by a trust decision.
    pub trust: Trust,
    /// While a macro's footprint is measured: every cell a command wrote, by sheet name, even
    /// where it wrote what was already there.
    pub touched: Option<Vec<(String, CellRef)>>,
    /// While a macro step runs: the structural edits its command made (the sheet's name, the
    /// edit), so the macro's inputs, output and Repeat ranges follow their cells as formulas do.
    pub edits: Option<Vec<(String, gridcraft_formula::adjust::Edit)>>,
    /// The references `edit.goTo` with `record: true` went to in this document, newest first,
    /// without names, each area written with its sheet (`Sheet1!B14:C22,Sheet1!F19:G30`).
    pub go_to_recent: Vec<String>,
    /// The Distinct Count PivotTable value fields (sheet, pivot, value) an .xlsx save has already
    /// told the user about (#3336), so only a field not yet disclosed raises the notice again.
    pub distinct_disclosed: Vec<(usize, usize, usize)>,
    /// The user enabled this workbook's macros (the message bar's Enable Content, or Macro
    /// Security set to enable all).
    pub macros_enabled: bool,
    /// Row and column inserts and deletes of the command running now, for a live session (the
    /// ids of the lines move with them). Cleared after every command.
    pub struct_log: Vec<gridcraft_collab::StructOp>,
}

static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
const UNDO_LIMIT: usize = 100;
/// Past this many entries the journal drops its oldest half.
const JOURNAL_MAX_ENTRIES: usize = 10_000;
/// Past this many bytes (entries serialized as JSON) the journal drops its oldest entries until
/// it is under half. Entries keep their full params so they replay (recorded scripts,
/// `engine.journal`), and a `file.open` holds the whole file as base64: without a size cap a
/// few opens of a large workbook keep tens of MB alive.
pub(crate) const JOURNAL_MAX_BYTES: usize = 64 * 1024 * 1024;
const UNDO_BYTES_LIMIT: usize = 128 * 1024 * 1024;

/// Comment and hyperlink text of a sheet: a changed sheet's snapshot keeps its own copy of these
/// strings (an edit deep-copies them), so they count against the history budget with the cells.
fn sheet_text_bytes(sheet: &gridcraft_model::Sheet) -> usize {
    let comments = sheet.comments.values().fold(0usize, |sum, c| {
        // The vectors' own storage counts too: an empty reply still takes an element.
        let replies = c.replies.iter().fold(0usize, |n, (a, t)| n.saturating_add(a.len()).saturating_add(t.len()));
        let replies = replies.saturating_add(c.replies.capacity().saturating_mul(std::mem::size_of::<(String, String)>()));
        let dates = c.dates.iter().fold(0usize, |n, d| n.saturating_add(d.len()));
        let dates = dates.saturating_add(c.dates.capacity().saturating_mul(std::mem::size_of::<String>()));
        sum.saturating_add(std::mem::size_of::<gridcraft_model::Comment>() + c.author.len() + c.text.len() + replies + dates)
    });
    sheet.hyperlinks.values().fold(comments, |sum, h| {
        sum.saturating_add(std::mem::size_of::<gridcraft_model::Hyperlink>() + h.target.len() + h.tooltip.as_ref().map_or(0, String::len))
    })
}

fn history_retained_bytes(older: &Workbook, newer: &Workbook) -> usize {
    let mut bytes = std::mem::size_of::<Workbook>();
    for (index, sheet) in older.sheets.iter().enumerate() {
        // Moving or inserting sheets must not charge unchanged sheets at a new index.
        if newer.sheets.iter().any(|next| Arc::ptr_eq(sheet, next)) {
            continue;
        }
        bytes = bytes.saturating_add(std::mem::size_of::<gridcraft_model::Sheet>());
        let empty = gridcraft_model::CellStore::new();
        let next = newer.sheets.get(index).map_or(&empty, |next| &next.cells);
        bytes = bytes.saturating_add(sheet.cells.retained_bytes_against(next));
        bytes = bytes.saturating_add(sheet_text_bytes(sheet));
    }
    // Snapshots share the macro list until a change to it; a snapshot with its own list keeps it.
    if !older.macros.shares(&newer.macros) {
        bytes = bytes.saturating_add(older.macros.estimated_bytes());
    }
    // A ribbon is owned by each snapshot: count its serialized size when it differs.
    if older.ribbon != newer.ribbon {
        bytes = bytes.saturating_add(older.ribbon.as_ref().and_then(|r| serde_json::to_vec(r).ok()).map_or(0, |v| v.len()));
    }
    bytes
}

fn push_history(history: &mut Vec<HistoryEntry>, label: String, wb: Arc<Workbook>, next: &Workbook, selection: Selection) {
    push_history_with_budget(history, label, wb, next, selection, UNDO_BYTES_LIMIT);
}

fn push_history_with_budget(
    history: &mut Vec<HistoryEntry>,
    label: String,
    wb: Arc<Workbook>,
    next: &Workbook,
    selection: Selection,
    byte_budget: usize,
) {
    push_entry(history, label, wb, next, selection);
    trim_to_budget(history, byte_budget);
}

/// Adds a step without applying the limits: inside a command they wait for the outermost
/// command to collapse its steps (see [`Session::trim_history`]).
fn push_entry(history: &mut Vec<HistoryEntry>, label: String, wb: Arc<Workbook>, next: &Workbook, selection: Selection) {
    let retained_bytes = history_retained_bytes(&wb, next);
    history.push(HistoryEntry { label, wb, selection, retained_bytes });
}

/// Drops the oldest steps past [`UNDO_LIMIT`] or `byte_budget`, always keeping the latest one
/// (even if that one edit exceeds the budget).
fn trim_to_budget(history: &mut Vec<HistoryEntry>, byte_budget: usize) {
    let mut total = history.iter().fold(0usize, |sum, entry| sum.saturating_add(entry.retained_bytes));
    while history.len() > 1 && (history.len() > UNDO_LIMIT || total > byte_budget) {
        total = total.saturating_sub(history.remove(0).retained_bytes);
    }
}

/// A writer that only counts the bytes written to it.
struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl DocState {
    /// A document for `wb`, which came from where `trust` says: [`Trust::FromFile`] for anything
    /// read from bytes (a file, a download, a recovery copy), [`Trust::Local`] only for a workbook
    /// made in this session.
    pub fn new(mut wb: Workbook, path: Option<String>, title: String, trust: Trust) -> DocState {
        let _ = gridcraft_model::PIVOT_INDEXER.set(pivot::index_cells);
        let mut calc = Calc::new();
        calc.recalc_all(&mut wb);
        Self::with_calc(wb, calc, path, title, trust)
    }
    /// A workbook as its file saved it: the dependency graph is built but nothing is
    /// evaluated, so every value is the one the file holds until an edit reaches it. `trust`
    /// is as for [`DocState::new`].
    pub fn from_saved(wb: Workbook, path: Option<String>, title: String, trust: Trust) -> DocState {
        let mut calc = Calc::new();
        calc.rebuild(&wb);
        Self::with_calc(wb, calc, path, title, trust)
    }
    fn with_calc(mut wb: Workbook, calc: Calc, path: Option<String>, title: String, trust: Trust) -> DocState {
        // Equations arrive without a layout (files never store one); painting reads only the cache.
        wb.refresh_equations();
        let scripts_trusted = !cmd::extra::has_scripts(&wb);
        let wb = Arc::new(wb);
        let mut sel = Selection::at(wb.active().map(|s| s.view_active).unwrap_or_default());
        // A merged active cell is selected whole, as a click on it selects it (#1348).
        if let Some(sh) = wb.active() {
            sel.expand_merges(sh);
        }
        DocState {
            exported: None,
            saved: wb.clone(),
            wb,
            calc,
            selection: sel,
            undo: vec![],
            redo: vec![],
            path,
            revision: 1,
            uid: NEXT_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            title,
            sheet_selections: vec![],
            unlocked_ranges: vec![],
            content_kind: None,
            read_only_source: None,
            open_source: None,
            scripts_trusted,
            trust,
            touched: None,
            edits: None,
            go_to_recent: vec![],
            distinct_disclosed: vec![],
            macros_enabled: false,
            struct_log: vec![],
        }
    }

    /// A document whose formulas aren't calculated yet: [`DocState::settle`] calculates them.
    /// Opening a file sends `documentOpened` in between (plugin protocol 2.2).
    pub fn unsettled(wb: Workbook, path: Option<String>, title: String, trust: Trust) -> DocState {
        let mut doc = Self::with_calc(wb, Calc::new(), path, title, trust);
        // Nothing is calculated yet: the workbook as opened is what Save would write.
        doc.calc = Calc::new();
        doc
    }

    /// The first full calculation of a new or opened document; it stays unmodified.
    pub fn settle(&mut self) {
        let dirty = self.is_dirty();
        let doc = self.calling_document();
        // Calculated in place: the saved copy, the same workbook until now, isn't kept meanwhile.
        let saved = std::mem::replace(&mut self.saved, Arc::new(Workbook::new()));
        let saved = if dirty {
            Some(saved)
        } else {
            drop(saved);
            None
        };
        let (calc, wb) = (&mut self.calc, Arc::make_mut(&mut self.wb));
        gridcraft_calc::external::with_document(Some(doc), || calc.recalc_all(wb));
        self.saved = saved.unwrap_or_else(|| self.wb.clone());
    }

    /// The document as plugin functions are told (protocol 2.2): its file, name and session id.
    pub fn calling_document(&self) -> gridcraft_calc::external::CallingDocument {
        let path = self.path.as_deref().or(self.open_source.as_deref()).map(cmd::plugins::absolute_path);
        gridcraft_calc::external::CallingDocument { path, name: self.display_title(), id: self.session_id() }
    }

    /// An id for the document that stays the same while the app runs, saved or not (`doc-3`).
    pub fn session_id(&self) -> String {
        format!("doc-{}", self.uid)
    }

    /// Runs `f` with this document as the workbook plugin functions are calculated for.
    pub fn with_calling<R>(&self, f: impl FnOnce() -> R) -> R {
        gridcraft_calc::external::with_document(Some(self.calling_document()), f)
    }
    pub fn is_dirty(&self) -> bool {
        !Arc::ptr_eq(&self.wb, &self.saved)
    }
    pub fn sheet_index(&self) -> usize {
        self.wb.active_sheet()
    }
    /// Records the view state that is saved with the file (`sheetView topLeftCell`, the active
    /// cell): the first visible cell of the scrolling area per sheet index in `tops`, and the
    /// active sheet's active cell. View state never makes the workbook dirty.
    pub fn store_view(&mut self, tops: &[(usize, CellRef)]) {
        let active = self.selection.active;
        let si = self.wb.active_sheet();
        let changed = tops.iter().any(|(i, c)| self.wb.sheets.get(*i).is_some_and(|sh| sh.view_top_left != *c))
            || self.wb.sheets.get(si).is_some_and(|sh| sh.view_active != active);
        if !changed {
            return;
        }
        let dirty = self.is_dirty();
        let wb = Arc::make_mut(&mut self.wb);
        for (i, c) in tops {
            if let Some(sh) = wb.sheets.get_mut(*i)
                && sh.view_top_left != *c
            {
                Arc::make_mut(sh).view_top_left = *c;
            }
        }
        if let Some(sh) = wb.sheets.get_mut(si)
            && sh.view_active != active
        {
            Arc::make_mut(sh).view_active = active;
        }
        if !dirty {
            self.saved = self.wb.clone();
        }
    }
    pub fn display_title(&self) -> String {
        self.path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.title.clone())
    }
}

/// Engine-side preferences.
#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    /// After pressing Enter, move the selection: "down", "right", "up", "left", "none".
    pub enter_direction: String,
    pub autocomplete: bool,
    pub user_name: String,
    pub default_font: String,
    pub default_font_size: f32,
    pub sheets_in_new_workbook: usize,
    pub r1c1: bool,
    /// Words added with Add to Dictionary.
    pub user_dictionary: Vec<String>,
    /// View › Show › Formula Bar (an application option in Excel, not saved in the file).
    pub formula_bar: bool,
    /// The statistics the status bar shows for a selection (right-click the status bar).
    pub status_bar: StatusBarStats,
    /// Formulas › Recently Used: the functions most recently entered in a formula, newest first
    /// (at most [`recent::MAX`]; see [`recent`]). An application list, as in Excel.
    #[serde(deserialize_with = "recent::lenient")]
    pub recent_functions: Vec<String>,
    /// Ids of the plugins turned off in File › Options › Add-ins.
    pub disabled_plugins: Vec<String>,
    /// Developer › Macro Security: `disable` (no macros run), `prompt` (a workbook's macros run
    /// once the user enables them for it; the default) or `enable` (all run).
    pub macro_security: String,
    /// Live sessions: this person's stable id (made on first use) and colour (`#RRGGBB`).
    pub collab_user_id: String,
    pub collab_color: String,
}

/// The selection statistics shown on the status bar, set with `view.statusBar`. Excel turns on
/// Average, Count and Sum by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusBarStats {
    pub average: bool,
    pub count: bool,
    pub numerical_count: bool,
    pub minimum: bool,
    pub maximum: bool,
    pub sum: bool,
}

impl Default for StatusBarStats {
    fn default() -> Self {
        StatusBarStats { average: true, count: true, numerical_count: false, minimum: false, maximum: false, sum: true }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            enter_direction: "down".into(),
            autocomplete: true,
            user_name: "GridCraft User".into(),
            default_font: gridcraft_model::DEFAULT_FONT.into(),
            default_font_size: gridcraft_model::DEFAULT_FONT_SIZE,
            sheets_in_new_workbook: 1,
            r1c1: false,
            user_dictionary: vec![],
            formula_bar: true,
            status_bar: StatusBarStats::default(),
            recent_functions: recent::defaults(),
            disabled_plugins: vec![],
            macro_security: "prompt".into(),
            collab_user_id: String::new(),
            collab_color: String::new(),
        }
    }
}

/// Requests from commands to the UI (open a dialog, show a message…).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum UiRequest {
    Dialog(String, Json),
    Message(String),
    /// Start editing the active cell (F2) with optional initial text.
    EditCell(Option<String>),
    /// Put a defined name at the caret of the cell being edited, in place of selected text; with
    /// no edit under way, start editing the active cell with `=` and the name.
    InsertName(String),
    OpenUrl(String),
    /// Open an Office add-in's task pane (its `plugin` id, the pane's title and page). Panes with
    /// the same `pane` id are one pane.
    OfficePane {
        plugin: String,
        title: String,
        url: String,
        pane: Option<String>,
    },
    /// Call a function of an Office add-in's function file (a page with no pane); `control` is
    /// the manifest's control id (the function's `event.source.id`).
    OfficeFunction {
        plugin: String,
        url: String,
        function: String,
        control: String,
    },
}

/// Width in points of one line of text drawn in a cell font, measured by a front end that has
/// the font the grid draws with. With `exact` false the front end may answer with a cheaper
/// measure that is never narrower (AutoFit asks for it on columns with many distinct values).
/// Commands call it while they run, so a front end must not run commands while holding a lock
/// the measure takes (egui's: see `theme::cell_text_width` in the UI crate).
pub type TextWidth = Arc<dyn Fn(&str, &model::Font, bool) -> f32 + Send + Sync>;

#[derive(Default)]
pub struct Session {
    docs: Vec<DocState>,
    /// Index in `docs` of the active window's workbook.
    active: usize,
    /// Windows on the open workbooks ([`windows`]); every workbook has at least one.
    windows: Vec<WindowState>,
    active_window: Option<u64>,
    /// Last window id handed out.
    next_window: u64,
    /// Window activation counter (most recently used order).
    activation: u64,
    pub clipboard: Option<Clipboard>,
    pub prefs: Prefs,
    pub mode: Mode,
    /// Commands run so far, without their passwords ([`cmd::journal_params`]).
    pub journal: Vec<(String, Json)>,
    /// Serialized size of each journal entry, measured once when it is pushed, and their sum.
    journal_sizes: Vec<usize>,
    journal_bytes: usize,
    /// While a dry run runs (the footprint, `macro.check`), its commands are not journaled: the
    /// dry run is put back, and journaling it would evict the person's own oldest entries.
    pub(crate) journal_paused: u32,
    pub ui_requests: Vec<UiRequest>,
    /// Format painter source style (sticky when double-clicked).
    pub format_painter: Option<(Arc<Workbook>, usize, RangeRef, bool)>,
    /// Find state (last search).
    pub last_find: Option<Json>,
    /// View › Show › Ruler is off (rulers in Page Layout view; an application option).
    pub hide_ruler: bool,
    /// Journal position where Automate › Record Actions started.
    pub recording: Option<usize>,
    /// The document whose journal the Developer recording started in.
    pub recording_doc: Option<u64>,
    /// The recording buffer while a recorder runs ([`Session::start_recording`]): top-level
    /// commands with the place they ran in, kept apart from the journal.
    pub recorder: Option<record::Recorder>,
    /// How many `execute` calls are running (0 between top-level commands).
    depth: u32,
    /// The steps the last successful `automate.runScript` or `macro.run` ran while a recorder was
    /// on, for the recorder to keep with that step (see [`record::Recorder::ran`]); taken by the
    /// recording hook.
    pub(crate) script_ran: Option<Vec<(String, Json)>>,
    /// Macros the person allowed to run in this session: (document uid, the macro's content as
    /// canonical JSON, from [`macros::fingerprint`]).
    pub macro_approvals: std::collections::HashSet<(u64, String)>,
    /// The macro being debugged, between debugger actions.
    pub macro_debug: Option<macros::debug::Debugger>,
    /// Where the macro recorder started (beside `recorder`, its buffer).
    pub macro_recording: Option<macros::recorder::RecordingStart>,
    /// Draw tab tool: "" (select), "pen" or "eraser"; pen colour and width.
    pub draw_tool: String,
    pub draw_color: String,
    pub draw_width: f32,
    /// Review › Show Comments: the Comments pane is open.
    pub comments_pane: bool,
    /// Review › Notes › Show All Notes: every note is displayed. An application display setting
    /// (like Excel's comment indicator option), so it's not saved in the file.
    pub show_all_notes: bool,
    /// Whether `link.open` may open web and e-mail addresses without the user's confirmation
    /// (#2181). Host code sets it; no command does.
    pub link_policy: links::LinkPolicy,
    /// Open undo groups, innermost last.
    groups: Vec<OpenGroup>,
    next_group: u64,
    /// Counts group begins and ends, so `execute` can tell that a command opened or closed one.
    group_epoch: u64,
    /// Where the last group ended, so `execute` can tell a command's own changes from its group's.
    group_step: Option<GroupStep>,
    /// For each running command, innermost last: its document and that document's undo length
    /// when it began. Steps before that length are not touched while the command runs (see
    /// [`Session::bound_tail`]).
    marks: Vec<(u64, usize)>,
    /// Measures cell text for AutoFit Column Width. Without it (CLI, MCP) AutoFit uses
    /// [`cmd::format::approx_text_width`].
    pub text_width: Option<TextWidth>,
    /// Live sessions (plugin protocol 2).
    pub collab: collab::Collab,
}

impl Session {
    pub fn new() -> Session {
        Session::default()
    }
    pub fn documents(&self) -> &[DocState] {
        &self.docs
    }
    pub fn active_index(&self) -> usize {
        self.active
    }
    /// Makes the workbook at `i` active, in its most recently active window (unless the active
    /// window already shows it).
    pub fn set_active(&mut self, i: usize) {
        let Some(uid) = self.docs.get(i).map(|d| d.uid) else { return };
        if self.active == i && self.active_window.and_then(|w| self.window(w)).is_some_and(|w| w.doc_uid == uid) {
            return;
        }
        if let Some(w) = self.doc_window(uid) {
            self.activate_window(w);
        }
    }
    pub fn active(&self) -> Option<&DocState> {
        self.docs.get(self.active)
    }
    /// Where the open workbook with this [`DocState::uid`] is in [`Session::documents`].
    pub fn document_index(&self, uid: u64) -> Option<usize> {
        self.docs.iter().position(|d| d.uid == uid)
    }
    pub fn active_mut(&mut self) -> Option<&mut DocState> {
        self.docs.get_mut(self.active)
    }
    pub fn doc(&self) -> Result<&DocState> {
        self.active().ok_or(EngineError::NoDocument)
    }
    pub fn doc_mut(&mut self) -> Result<&mut DocState> {
        self.active_mut().ok_or(EngineError::NoDocument)
    }
    /// The warning an edit of `at` on `sheet` gets from sheet protection, or `None` when the edit
    /// is allowed. Front ends ask before opening an editor, so typing into a locked cell never
    /// leaves a draft that can't be entered (and so blocks saving).
    pub fn locked_cell_message(&self, sheet: usize, at: CellRef) -> Option<String> {
        let d = self.active()?;
        let sh = d.wb.sheet(sheet)?;
        if !sh.is_protected() || !d.wb.styles.get(sh.style_id(at)).protection.locked {
            return None;
        }
        cmd::locked_cell_error(sh, at, &d.unlocked_ranges)
    }
    /// Opens a workbook in a new window, which becomes the active one.
    pub fn add_document(&mut self, d: DocState) -> usize {
        let uid = d.uid;
        self.docs.push(d);
        let w = self.push_window(uid);
        self.activate_window(w);
        self.docs.len() - 1
    }
    /// Closes a workbook and its windows; the most recently active remaining window comes forward.
    pub fn close_document(&mut self, i: usize) {
        if i < self.docs.len() {
            let d = self.docs.remove(i);
            cmd::office::release_workbook(d.uid);
            self.groups.retain(|g| g.doc != d.uid);
            // A macro being debugged in this workbook ends with it; its group just went.
            if self.macro_debug.as_ref().is_some_and(|m| m.doc == d.uid) {
                self.macro_debug = None;
            }
            self.windows.retain(|w| w.doc_uid != d.uid);
            if self.active_window.is_some_and(|w| self.window(w).is_none()) {
                self.activate_recent();
            } else if let Some(di) = self.active_window.and_then(|w| self.window(w)).and_then(|w| self.document_index(w.doc_uid)) {
                self.active = di;
            }
        }
    }
    /// A new blank workbook titled `BookN`.
    pub fn new_workbook(&mut self) -> usize {
        let n = (1..).find(|n| !self.docs.iter().any(|d| d.title == format!("Book{n}") && d.path.is_none())).unwrap_or(1);
        let mut wb = Workbook::new();
        wb.props.author = self.prefs.user_name.clone();
        for _ in 1..self.prefs.sheets_in_new_workbook.clamp(1, 255) {
            let name = wb.next_sheet_name();
            wb.sheets.push(Arc::new(gridcraft_model::Sheet::new(name)));
        }
        self.add_document(DocState::new(wb, None, format!("Book{n}"), Trust::Local))
    }

    /// Journals a command, then trims the oldest entries past either cap. A recording in progress
    /// keeps pointing at the same entry (the steps the trim dropped are lost).
    fn push_journal(&mut self, id: &str, params: Json) {
        // Counted as it is written, without building the text: a paste's params can be MBs.
        let size = |e: &(String, Json)| {
            let mut counter = ByteCounter(0);
            serde_json::to_writer(&mut counter, e).map_or(0, |()| counter.0)
        };
        // `journal` is public: if it was changed from outside, measure it again.
        if self.journal_sizes.len() != self.journal.len() {
            self.journal_sizes = self.journal.iter().map(size).collect();
            self.journal_bytes = self.journal_sizes.iter().sum();
        }
        let entry = (id.to_string(), params);
        let entry_size = size(&entry);
        self.journal.push(entry);
        self.journal_sizes.push(entry_size);
        self.journal_bytes = self.journal_bytes.saturating_add(entry_size);
        let len = self.journal.len();
        let mut n = if len > JOURNAL_MAX_ENTRIES { len - JOURNAL_MAX_ENTRIES / 2 } else { 0 };
        let mut kept = self.journal_bytes.saturating_sub(self.journal_sizes.iter().take(n).sum());
        if self.journal_bytes > JOURNAL_MAX_BYTES {
            // The newest entry stays even when it is larger than the cap on its own.
            while kept > JOURNAL_MAX_BYTES / 2 && n + 1 < len {
                kept = kept.saturating_sub(self.journal_sizes.get(n).copied().unwrap_or(0));
                n += 1;
            }
        }
        if n > 0 {
            self.journal.drain(..n);
            self.journal_sizes.drain(..n);
            self.journal_bytes = kept;
            self.recording = self.recording.map(|r| r.saturating_sub(n));
        }
    }

    /// Cuts the journal back to its first `keep` entries, with its size bookkeeping.
    pub(crate) fn truncate_journal(&mut self, keep: usize) {
        if self.journal_sizes.len() == self.journal.len() {
            self.journal_sizes.truncate(keep);
            self.journal_bytes = self.journal_sizes.iter().sum();
        }
        self.journal.truncate(keep);
        self.recording = self.recording.map(|r| r.min(self.journal.len()));
    }

    pub fn commands(&self) -> Vec<CommandInfo> {
        command_specs().iter().map(|c| c.info(self)).collect()
    }

    /// Runs a command by id. Undoable commands record a history step when the workbook changed,
    /// unless an undo group is open on the document (the group then makes the step).
    /// Panics inside commands are caught and reported; the workbook is restored. In a live
    /// session, the outermost command's change is shared as one update, and Undo and Redo are
    /// the person's own.
    pub fn execute(&mut self, id: &str, params: Json) -> Result<Json> {
        // The outermost command's change is what a live session shares, and a room decides
        // which commands it takes itself (collab.*) or refuses to a read-only peer.
        let outermost = self.depth == 0;
        if outermost
            && !self.collab.rooms.is_empty()
            && let Some(r) = collab::intercept(self, id, &params)
        {
            return r;
        }
        let office_load_only = id == "office.sync"
            && params.get("actions").and_then(Json::as_array).is_some_and(|a| a.iter().all(|x| x.get("op").and_then(Json::as_str) == Some("load")));
        if !self.collab.rooms.is_empty()
            && let Some(spec) = find_command(id)
            && spec.undoable
            && !office_load_only
            && let Some(why) = {
                // Stopping a recording saves into its starting workbook, so check that
                // workbook's room rather than whatever window is active now.
                let stop_target = (id == "developer.recordMacro" && cmd::developer::record_macro_stops(self.recording.is_some(), &params))
                    .then_some(self.recording_doc)
                    .flatten();
                match stop_target {
                    Some(uid) => collab::read_only_for(self, uid),
                    None => collab::read_only(self),
                }
            }
        {
            return Err(EngineError::Disabled(id.to_string(), why));
        }
        let r = self.execute_inner(id, params);
        if outermost {
            collab::after_command(self);
            self.recalc_invalidated();
        }
        r
    }

    /// Recalculates the workbooks whose formulas call plugin functions invalidated since the last
    /// time (`host/functions/invalidate`, protocol 2.2). Runs after each command and between
    /// frames; a workbook that had no unsaved changes still has none. True when there were any.
    pub fn recalc_invalidated(&mut self) -> bool {
        let names = gridcraft_plugin::take_invalidated();
        if names.is_empty() {
            return false;
        }
        cmd::plugins::recalc_users_keeping_saved(self, &names);
        true
    }

    fn execute_inner(&mut self, id: &str, params: Json) -> Result<Json> {
        let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        if let Err(why) = (spec.enabled)(self) {
            return Err(EngineError::Disabled(id.to_string(), why));
        }
        // A debugger whose undo group something else ended locks nothing any more (`macro.debug`
        // itself says that the run had ended).
        if id != "macro.debug" {
            macros::debug::drop_if_ended(self);
        }
        let query = !spec.journal && !spec.undoable;
        // While a macro is being debugged its undo group is open, and its workbook is locked:
        // between steps only the debugger, queries and commands that look around run there
        // (`macros::debug::LOOKS_AROUND`). Anything else waits, undoable or not (saving, view
        // modes, stopping Record Actions, which saves a script), also when another command runs
        // it. Only the run's own steps go ahead. Other workbooks stay editable.
        let locked = self.active().is_some_and(|d| self.macro_debug.as_ref().is_some_and(|m| m.locks(d.uid) && !m.stepping()));
        if locked && !macros::debug::runs_while_locked(id, query) {
            return Err(EngineError::Disabled(id.to_string(), macros::debug::BUSY.into()));
        }
        let before = self.active().map(|d| (d.uid, d.wb.clone(), d.selection.clone()));
        // A dry run inside this command that a panic cuts short leaves journaling paused and its
        // touch log open; the panic branch puts both back.
        let paused_before = self.journal_paused;
        let params = if params.is_null() { Json::Object(Default::default()) } else { params };
        let (first_group, group_epoch) = (self.next_group, self.group_epoch);
        // Whether a group was open on the document before the command, and how long its history was.
        let start = before.as_ref().and_then(|(uid, ..)| self.docs.iter().find(|d| d.uid == *uid).map(|d| (self.in_group(*uid), d.undo.len())));
        // A command that panics leaves the history as it found it: the steps commands nested in it
        // made or undid, and the redo history they cleared, come back. A length is not enough,
        // because a nested `edit.undo` removes entries. A query or a chat change runs nothing
        // that changes the history (`every_query_leaves_the_history_alone` runs each query), so
        // it needs no copy; front ends run queries all the time.
        let history_before = before.as_ref().filter(|_| spec.changes_history).and_then(|(uid, ..)| {
            #[cfg(test)]
            tests::HISTORY_COPIES.with(|n| n.set(n.get().saturating_add(1)));
            self.docs.iter().find(|d| d.uid == *uid).map(|d| (d.undo.clone(), d.redo.clone()))
        });
        // The groups open on the document before the command (usually none), for the same reason.
        let groups_before: Vec<(u64, String, Arc<Workbook>, Selection)> = match &before {
            Some((uid, ..)) => {
                self.groups.iter().filter(|g| g.doc == *uid).map(|g| (g.id, g.label.clone(), g.wb.clone(), g.selection.clone())).collect()
            }
            None => Vec::new(),
        };
        // The recorder keeps top-level calls with the place they ran in.
        let place = (self.depth == 0 && self.recorder.is_some()).then(|| match self.active() {
            Some(d) => (d.uid, d.wb.active_sheet(), d.wb.active().map(|sh| sh.name.clone()).unwrap_or_default(), d.selection.clone()),
            None => (0, 0, String::new(), Selection::default()),
        });
        let doc_uid = before.as_ref().map(|(uid, ..)| *uid);
        let requests_before = self.ui_requests.len();
        let marked = doc_uid.zip(start).map(|(uid, (_, len))| (uid, len));
        self.marks.extend(marked);
        self.depth = self.depth.saturating_add(1);
        // Plugin functions calculated by the command are told which workbook calls them: the
        // active one (commands that calculate another document say so themselves).
        let calling = self.active().map(DocState::calling_document);
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gridcraft_calc::external::with_document(calling, || (spec.run)(self, &params))));
        self.depth = self.depth.saturating_sub(1);
        if marked.is_some() {
            self.marks.pop();
        }
        let result = match result {
            Ok(r) => r,
            Err(p) => {
                let msg = p
                    .downcast_ref::<&str>()
                    .map(ToString::to_string)
                    .or_else(|| p.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "panic".into());
                // Restore the workbook and its history as they were, and drop the undo groups the
                // command opened.
                self.groups.retain(|g| g.id < first_group);
                let group_open = before.as_ref().is_some_and(|(uid, ..)| self.groups.iter().any(|g| g.doc == *uid));
                if let Some((uid, wb, sel)) = &before
                    && let Some(d) = self.docs.iter_mut().find(|d| d.uid == *uid)
                {
                    d.wb = wb.clone();
                    d.selection = sel.clone();
                    if let Some((undo, redo)) = history_before {
                        d.undo = undo;
                        d.redo = redo;
                    }
                    // A group open before the command and ended or rolled back inside it stays
                    // ended (its token went with the command), and keeps a step from its start to
                    // the restored workbook, so Undo still returns to the state before the group.
                    if !group_open
                        && let Some((_, label, wb, selection)) = groups_before.into_iter().min_by_key(|g| g.0)
                        && !Arc::ptr_eq(&wb, &d.wb)
                    {
                        push_entry(&mut d.undo, label, wb, &d.wb, selection);
                        d.redo.clear();
                    }
                    d.calc.rebuild(&d.wb);
                }
                if self.journal_paused != paused_before {
                    self.journal_paused = paused_before;
                    for d in self.docs.iter_mut() {
                        d.touched = None;
                    }
                }
                if self.depth == 0 {
                    // Only the `macro.debug` call itself can lose the run's place: a command nested
                    // in a step that panics is an error of that step, which the run handles.
                    macros::debug::recover(self);
                    self.trim_history();
                    self.group_step = None;
                }
                return Err(EngineError::Internal(id.to_string(), msg));
            }
        };
        // A command that fails leaves none of its own undo groups open (a `?` between
        // `group_begin` and `group_end`): each is rolled back as `group_rollback` does. Only a
        // command that succeeds keeps a group it opened (a debugger's start).
        if result.is_err() {
            self.rollback_groups_from(first_group);
        }
        if spec.journal && result.is_ok() {
            // A command that started recording is not part of the recording; one that stopped it
            // finds no recorder. A menu-style call that only opened a dialog (`file.open` with no
            // file, `home.formatCells` with no style) is not recorded either: the dialog's own
            // call is, so playing the recording back runs the command once, with its parameters.
            // A call that opened a dialog and changed the workbook too (a script with an edit before
            // a menu-style step) is recorded: the edit happened, and the dialog's confirming call
            // is a step of its own.
            let opened_dialog = self.ui_requests.get(requests_before..).is_some_and(|new| new.iter().any(|q| matches!(q, UiRequest::Dialog(..))));
            let changed = before.as_ref().is_some_and(|(uid, wb, _)| self.docs.iter().any(|d| d.uid == *uid && !Arc::ptr_eq(&d.wb, wb)));
            if let Some((doc, sheet, sheet_name, selection)) = place.filter(|_| (!opened_dialog || changed) && !record::NOT_RECORDED.contains(&id))
                && let Some(rec) = self.recorder.as_mut()
            {
                // A toggle (Bold) is recorded with the state it set, as Excel records
                // `Bold = True`: playing it back sets that state rather than flipping it again.
                let params = match &result {
                    Ok(r) if params.is_object() => record::with_toggle_state(id, cmd::journal_params(&params), r),
                    _ => cmd::journal_params(&params),
                };
                let kept = rec.push(record::RecordedStep { doc, sheet, sheet_name, selection, id: id.to_string(), params });
                // A script or macro run is kept with the steps it ran, so editing or deleting the
                // script or macro before the recording stops does not change what was recorded.
                if let Some(ran) = self.script_ran.take()
                    && kept
                    && matches!(id, "automate.runScript" | "macro.run")
                {
                    rec.attach_ran(ran);
                }
            }
            if self.journal_paused == 0 {
                self.push_journal(id, cmd::journal_params(&params));
                recent::note(&mut self.prefs.recent_functions, id, &params);
            }
        }
        // Inside an undo group the group owns the step. A command that ended a group open before
        // it leaves the group its step and makes one of its own for what it changed after the end.
        // A command that opened and closed its own groups makes one step of its own, which
        // replaces the steps those groups made.
        let epoch_changed = self.group_epoch != group_epoch;
        let in_group_now = before.as_ref().is_some_and(|(uid, ..)| self.in_group(*uid));
        let was_open = start.is_some_and(|(was_open, _)| was_open);
        if spec.undoable
            && let Some((uid, wb, sel)) = before
            && let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid)
            && !Arc::ptr_eq(&d.wb, &wb)
        {
            let label = spec.label.trim_end_matches('…').to_string();
            if in_group_now {
                // A group this command opened and left open (a debugger's start) takes the
                // command's start as its own, so what the command changed before opening it is
                // part of the group's step and not a step of its own.
                if !was_open
                    && let Some((_, len)) = start
                    && let Some(g) = self.groups.iter_mut().filter(|g| g.doc == uid && g.id >= first_group).min_by_key(|g| g.id)
                {
                    g.start = len;
                    g.wb = wb;
                    g.selection = sel;
                }
            } else if epoch_changed && was_open {
                // The group it ended made its step; changes after the end, whether direct or by
                // nested commands, are the command's own step from where the group ended.
                if let Some(step) = self.group_step.as_ref().filter(|g| g.doc == uid)
                    && (d.undo.len() > step.len || !Arc::ptr_eq(&step.after, &d.wb))
                {
                    d.undo.truncate(step.len);
                    push_entry(&mut d.undo, label, step.after.clone(), &d.wb, step.selection.clone());
                    d.redo.clear();
                }
            } else {
                let mut label = label;
                if epoch_changed && let Some((_, len)) = start {
                    // A command whose only step is its group's keeps that name ("Run Macro: Totals").
                    // That is so only when the one entry the command added is a group's step from
                    // the command's own start to its own result: an entry a nested command made,
                    // a group step of an earlier command (undone since), or a group's step that
                    // the command edited past all name the step after the command instead.
                    if d.undo.len() == len + 1
                        && let Some(last) = d.undo.last()
                        && Arc::ptr_eq(&last.wb, &wb)
                        && self.group_step.as_ref().is_some_and(|g| g.doc == uid && g.stepped && Arc::ptr_eq(&g.after, &d.wb))
                    {
                        label = last.label.clone();
                    }
                    d.undo.truncate(len);
                }
                push_entry(&mut d.undo, label, wb, &d.wb, sel);
                d.redo.clear();
            }
            // Inside a group the redo history waits for the group: `group_end` clears it when the
            // group becomes a step, and `group_rollback` puts it back as it was.
            d.revision += 1;
        }
        // The history limit applies once the outermost command has collapsed its steps, so the
        // lengths it compared stay true. Meanwhile the steps made inside it are bounded on their own.
        if self.depth == 0 {
            self.trim_history();
            self.group_step = None;
        } else if let Some(uid) = doc_uid {
            self.bound_tail(uid);
        }
        result
    }

    /// Runs `f` as one undo step labelled `label` on the active document: whatever commands `f`
    /// runs, one Undo brings back the workbook as it was before. If `f` fails, every change it made
    /// is rolled back and its error is returned. Groups nest; the outermost one makes the step.
    pub fn grouped<R>(&mut self, label: &str, f: impl FnOnce(&mut Session) -> Result<R>) -> Result<R> {
        let token = self.group_begin(label)?;
        let doc = token.doc();
        // A panic in `f` rolls the group back before it goes on, so a caller that catches it
        // (outside `execute`, which drops a command's groups itself) finds no group left open.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))) {
            Ok(Ok(r)) => match self.group_end(token) {
                Ok(_) => Ok(r),
                // `f` closed the group's document (`file.close`, or `file.open` taking the place of
                // an untouched new workbook), and the group went with it: nothing is left to undo.
                Err(_) if !self.docs.iter().any(|d| d.uid == doc) => Ok(r),
                Err(e) => Err(e),
            },
            Ok(Err(e)) => {
                // The error from `f` is the one to report. A rollback fails only when the group
                // has already ended, and then there is nothing left to undo.
                let _ = self.group_rollback(token);
                Err(e)
            }
            Err(panic) => {
                let _ = self.group_rollback(token);
                std::panic::resume_unwind(panic)
            }
        }
    }

    /// Opens an undo group on the active document that can span several calls (for example a
    /// debugger that runs one step per call). Until [`Session::group_end`] or
    /// [`Session::group_rollback`], undoable commands on that document add no undo steps of their
    /// own, and Undo and Redo are unavailable there.
    pub fn group_begin(&mut self, label: &str) -> Result<GroupToken> {
        let d = self.doc()?;
        let g = OpenGroup {
            id: self.next_group,
            doc: d.uid,
            label: label.trim_end_matches('…').to_string(),
            start: d.undo.len(),
            wb: d.wb.clone(),
            selection: d.selection.clone(),
            redo: d.redo.clone(),
            recorded: self.recorder.as_ref().map(record::Recorder::mark),
            struct_ops: d.struct_log.len(),
            local_struct: Vec::new(),
            rollback_struct: Vec::new(),
        };
        let token = GroupToken { id: g.id, doc: g.doc };
        self.next_group = self.next_group.saturating_add(1);
        self.group_epoch = self.group_epoch.wrapping_add(1);
        self.groups.push(g);
        Ok(token)
    }

    /// Ends an undo group. If the workbook changed, the group becomes one undo step, unless it is
    /// nested in another open group on the same document, which then owns the step. Groups opened
    /// inside it and still open end with it. Returns whether the workbook changed.
    pub fn group_end(&mut self, token: GroupToken) -> Result<bool> {
        let g = self.take_group(&token)?;
        let outer = self.in_group(g.doc);
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == g.doc) else { return Ok(false) };
        // Steps pushed directly while the group was open fold into the group's step.
        d.undo.truncate(g.start);
        let changed = !Arc::ptr_eq(&d.wb, &g.wb);
        if changed && !outer {
            push_entry(&mut d.undo, g.label, g.wb, &d.wb, g.selection);
            d.redo.clear();
            d.revision += 1;
        }
        if !outer {
            self.group_step =
                Some(GroupStep { doc: g.doc, after: d.wb.clone(), selection: d.selection.clone(), len: d.undo.len(), stepped: changed });
        }
        // Inside a command, the outermost command applies the history limit when it finishes.
        if self.depth == 0 {
            self.trim_history();
        }
        Ok(changed)
    }

    /// Stops the running action on the document with uid `doc`: every undo group open on it is
    /// rolled back as [`Session::group_rollback`] does, putting back the workbook, selection, undo
    /// and redo history as they were when the outermost one began. Their tokens are then spent
    /// (ending or rolling one back reports that it has already ended). Returns whether a group
    /// was open. `automate.stopAction` runs it on the active document.
    pub fn abort_groups(&mut self, doc: u64) -> bool {
        let Some(id) = self.groups.iter().filter(|g| g.doc == doc).map(|g| g.id).min() else { return false };
        // Rolling back the outermost group ends the ones opened inside it.
        self.group_rollback(GroupToken { id, doc }).is_ok()
    }

    /// Rolls back every open undo group numbered `first` or later (the groups a failed command
    /// opened), outermost first on each document.
    fn rollback_groups_from(&mut self, first: u64) {
        let opened: Vec<(u64, u64)> = self.groups.iter().filter(|g| g.id >= first).map(|g| (g.id, g.doc)).collect();
        for (id, doc) in opened {
            // A group inside one rolled back before it is already gone.
            if self.groups.iter().any(|g| g.id == id) {
                let _ = self.group_rollback(GroupToken { id, doc });
            }
        }
    }

    /// Bounds the undo steps pushed while a command runs (a script of many steps, a subtotal per
    /// group): at most [`UNDO_LIMIT`] of them within [`UNDO_BYTES_LIMIT`], dropping the oldest.
    /// Only steps after the latest mark go: a running command's start, an open group's start and
    /// the end of the last group are positions the command or group collapses its steps by when
    /// it finishes, so what is before them stays as it is until [`Session::trim_history`].
    fn bound_tail(&mut self, uid: u64) {
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        let marks = self.marks.iter().filter(|(doc, _)| *doc == uid).map(|(_, len)| *len);
        let groups = self.groups.iter().filter(|g| g.doc == uid).map(|g| g.start);
        let step = self.group_step.as_ref().filter(|g| g.doc == uid).map(|g| g.len);
        let mark = marks.chain(groups).chain(step).max().unwrap_or(0).min(d.undo.len());
        let mut bytes = d.undo.iter().skip(mark).fold(0usize, |sum, e| sum.saturating_add(e.retained_bytes));
        while d.undo.len() > mark + 1 && (d.undo.len() - mark > UNDO_LIMIT || bytes > UNDO_BYTES_LIMIT) {
            bytes = bytes.saturating_sub(d.undo.remove(mark).retained_bytes);
        }
    }

    /// Drops the oldest undo steps past [`UNDO_LIMIT`] or [`UNDO_BYTES_LIMIT`]. A document with
    /// an open group waits for the group to end, because the group remembers where its steps start.
    fn trim_history(&mut self) {
        let groups = &self.groups;
        for d in self.docs.iter_mut().filter(|d| !groups.iter().any(|g| g.doc == d.uid)) {
            trim_to_budget(&mut d.undo, UNDO_BYTES_LIMIT);
        }
    }

    /// Ends an undo group by putting back the workbook, selection, undo and redo history as they
    /// were when it began.
    pub fn group_rollback(&mut self, token: GroupToken) -> Result<()> {
        let g = self.take_group(&token)?;
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == g.doc) else { return Ok(()) };
        if !Arc::ptr_eq(&d.wb, &g.wb) {
            d.wb = g.wb;
            d.calc.rebuild(&d.wb);
        }
        d.selection = g.selection;
        d.undo.truncate(g.start);
        d.redo = g.redo;
        // The structural ops the group's edits logged go with the edits: a kept op would make
        // the replica insert a line the workbook no longer has. Ops already published during the
        // group live in `rollback_struct` (rebased against remote changes): append their inverse
        // so the next flush reverts them on the replica and on peers too. An empty rebased list
        // means remote changes already removed every effect (never fall back to the un-rebased).
        d.struct_log.truncate(g.struct_ops);
        for op in g.rollback_struct.iter().rev() {
            let inv = if let Some(to) = op.move_to {
                gridcraft_collab::StructOp { at: to, count: op.count, insert: true, move_to: Some(op.at), ..op.clone() }
            } else {
                gridcraft_collab::StructOp { insert: !op.insert, move_to: None, ..op.clone() }
            };
            d.struct_log.push(inv);
        }
        d.revision += 1;
        // The steps recorded while the group was open go with their edits (all of them when the
        // recording started inside the group).
        if let Some(rec) = self.recorder.as_mut() {
            rec.cut_back(g.recorded.unwrap_or((0, 0)), g.doc);
        }
        // The record of the last group step stays when the document is back exactly where that
        // step left it (this group began there); otherwise the rollback is where the group ended.
        let kept = self.group_step.as_ref().is_some_and(|st| st.doc == g.doc && st.len == g.start && Arc::ptr_eq(&st.after, &d.wb));
        if !kept && !self.groups.iter().any(|o| o.doc == g.doc) {
            self.group_step = Some(GroupStep { doc: g.doc, after: d.wb.clone(), selection: d.selection.clone(), len: g.start, stepped: false });
        }
        Ok(())
    }

    /// Starts recording top-level commands into an empty buffer, replacing any recording in
    /// progress. Queries, failed commands and commands run by other commands are not recorded.
    pub fn start_recording(&mut self) {
        self.recorder = Some(record::Recorder::default());
    }

    /// Stops recording and returns what was recorded (`None` when nothing was recording).
    pub fn stop_recording(&mut self) -> Option<record::Recorder> {
        self.recorder.take()
    }

    /// Whether the recording buffer is collecting commands.
    pub fn is_recording(&self) -> bool {
        self.recorder.is_some()
    }

    /// How many commands are running: 0 between top-level commands, 1 inside one, 2 inside a
    /// command run by a command, and so on.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// Runs a command as a command in progress would (one level deeper), for tests of what a
    /// nested call may do.
    #[cfg(test)]
    pub(crate) fn execute_nested(&mut self, id: &str, params: Json) -> Result<Json> {
        self.depth = self.depth.saturating_add(1);
        let r = self.execute(id, params);
        self.depth = self.depth.saturating_sub(1);
        r
    }

    /// Whether the token's undo group is still open (nothing has ended or rolled it back).
    pub fn group_is_open(&self, token: &GroupToken) -> bool {
        self.groups.iter().any(|g| g.id == token.id)
    }

    /// Whether an undo group is open on the document with this uid.
    pub fn in_group(&self, doc: u64) -> bool {
        self.groups.iter().any(|g| g.doc == doc)
    }

    /// Removes the token's group and any group on the same document opened after it.
    fn take_group(&mut self, token: &GroupToken) -> Result<OpenGroup> {
        let ended = || EngineError::Other("That undo group has already ended.".into());
        let at = self.groups.iter().position(|g| g.id == token.id).ok_or_else(ended)?;
        let mut later = self.groups.split_off(at).into_iter();
        let g = later.next().ok_or_else(ended)?;
        self.groups.extend(later.filter(|o| o.doc != g.doc));
        self.group_epoch = self.group_epoch.wrapping_add(1);
        Ok(g)
    }

    pub fn run(&mut self, id: &str, params: Json) -> std::result::Result<Json, String> {
        self.execute(id, params).map_err(|e| e.to_string())
    }

    pub fn take_ui_requests(&mut self) -> Vec<UiRequest> {
        std::mem::take(&mut self.ui_requests)
    }

    /// Runs a command for a caller with no UI (MCP, CLI): queued UI requests are dropped, and a command that only
    /// queued a file dialog because it got no file (`file.open`, `file.saveAs`, `file.save` on a workbook with no
    /// file yet, `data.getData`) is an error instead of a silent success.
    pub fn execute_headless(&mut self, id: &str, params: Json) -> Result<Json> {
        let r = self.execute(id, params);
        let requests = self.take_ui_requests();
        let asked_for_file = requests.iter().any(|q| matches!(q, UiRequest::Dialog(name, _) if name == "open" || name == "saveAs"));
        // A call that only opened a dialog is not recorded (see `execute`), so the recording
        // has no step to take back here.
        if r.is_ok() && asked_for_file {
            let what = match id {
                "file.open" => "`path` or `base64`",
                "data.getData" | "data.fromTextCsv" => "`path` or `text`",
                _ => "`path`",
            };
            let msg = format!("missing {what}: programmatic calls never open dialogs");
            return Err(EngineError::BadParams { cmd: id.to_string(), msg });
        }
        r
    }
}

/// Convenience: the active workbook's active sheet.
pub fn active_sheet(s: &Session) -> Option<&gridcraft_model::Sheet> {
    s.active().and_then(|d| d.wb.active())
}

pub fn cell(r: u32, c: u32) -> CellRef {
    CellRef::new(r, c)
}

#[cfg(test)]
mod tests;
