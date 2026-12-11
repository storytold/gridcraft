//! Reconciles newly observed circular references with the end of the enclosing command.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use gridcraft_calc::{Calc, Key};
use gridcraft_core::{CellRef, RangeRef};
use gridcraft_formula::adjust::{Edit, adjust};
use gridcraft_formula::{Anchor, Expr, RefKind, Reference, SheetSel};
use gridcraft_model::{CalcMode, Workbook};

use crate::DocState;

pub(crate) type StructuralEdits = Vec<(String, Edit)>;

/// Append-only for the duration of a command: nested failure and rollback truncate the tail.
pub(crate) enum Change {
    Observed(Observation),
    Structural(StructuralChange),
    Restored { doc: u64, snapshot: Weak<Workbook> },
    ViewCopy { before: Weak<Workbook>, after: Weak<Workbook> },
}

impl Change {
    pub(crate) fn structural(doc: u64, before: &Arc<Workbook>, after: &Arc<Workbook>, relocation: Relocation) -> Self {
        Self::Structural(StructuralChange { doc, before: Arc::downgrade(before), after: Arc::downgrade(after), relocation })
    }

    pub(crate) fn view_copy(before: &Arc<Workbook>, after: &Arc<Workbook>) -> Option<Self> {
        (!Arc::ptr_eq(before, after)).then(|| Self::ViewCopy { before: Arc::downgrade(before), after: Arc::downgrade(after) })
    }

    pub(crate) fn restored(doc: u64, snapshot: &Arc<Workbook>) -> Self {
        Self::Restored { doc, snapshot: Arc::downgrade(snapshot) }
    }
}

pub(crate) struct Observation {
    doc: u64,
    location: Location,
}

impl Observation {
    pub(crate) fn new(doc: u64, calc: &Calc, representative: Key) -> Self {
        Self { doc, location: Location { representative, path: calc.circular_path(representative).map(<[_]>::to_vec) } }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Location {
    representative: Key,
    path: Option<Vec<Key>>,
}

pub(crate) struct StructuralChange {
    doc: u64,
    before: Weak<Workbook>,
    after: Weak<Workbook>,
    relocation: Relocation,
}

pub(crate) struct Relocation {
    sheets: Vec<String>,
    edits: StructuralEdits,
}

impl Relocation {
    pub(crate) fn new(workbook: &Workbook, edits: StructuralEdits) -> Option<Self> {
        (!edits.is_empty()).then(|| Self { sheets: workbook.sheets.iter().map(|sheet| sheet.name.clone()).collect(), edits })
    }

    pub(crate) fn cell(&self, (mut sheet, mut cell): Key) -> Option<Key> {
        for (target, edit) in &self.edits {
            let sheet_name = self.sheets.get(sheet)?;
            let destination = match edit {
                Edit::Move { from, to_row, to_col } => Some((target, from, *to_row, *to_col)),
                Edit::MoveToSheet { from, to_sheet, to_row, to_col } => Some((to_sheet, from, *to_row, *to_col)),
                _ => None,
            };
            if let Some((to_sheet, from, row, col)) = destination
                && sheet_name == to_sheet
                && !(sheet_name == target && from.contains(cell))
            {
                let start = CellRef::new(row, col);
                let end = start.offset(i64::from(from.height()) - 1, i64::from(from.width()) - 1)?;
                if RangeRef::new(start, end).contains(cell) {
                    return None;
                }
            }
            if sheet_name != target {
                continue;
            }
            let anchor = Anchor { row: cell.row, col: cell.col, row_abs: false, col_abs: false };
            let input = Expr::Ref(Reference { sheet: SheetSel::Current, kind: RefKind::Cell(anchor) });
            let Expr::Ref(output) = adjust(input, target, target, edit) else { return None };
            cell = output.range().start;
            if let Some(name) = output.sheet_name() {
                sheet = self.sheets.iter().position(|sheet| sheet == name)?;
            }
        }
        Some((sheet, cell))
    }

    pub(crate) fn path(&self, path: &[Key]) -> Option<Vec<Key>> {
        let mut moved = path.iter().map(|&key| self.cell(key)).collect::<Option<Vec<_>>>()?;
        if let Some((first, _)) = moved.iter().enumerate().min_by_key(|(_, key)| **key) {
            moved.rotate_left(first);
        }
        Some(moved)
    }

    fn location(&self, location: &Location) -> Option<Location> {
        let representative = self.cell(location.representative)?;
        let path = match &location.path {
            Some(path) => Some(self.path(path)?),
            None => None,
        };
        Some(Location { representative, path })
    }
}

struct Pending {
    doc: u64,
    location: Option<Location>,
    moves: Vec<Movement>,
}

struct Movement {
    before: Weak<Workbook>,
    after: Weak<Workbook>,
    old: Option<Location>,
    new: Option<Location>,
}

impl Pending {
    fn remap(&mut self, change: &StructuralChange) {
        let moved = self.location.as_ref().and_then(|old| change.relocation.location(old));
        if moved != self.location {
            self.moves.push(Movement { before: change.before.clone(), after: change.after.clone(), old: self.location.take(), new: moved.clone() });
            self.location = moved;
        }
    }

    fn restore(&mut self, snapshot: &Weak<Workbook>, views: &ViewCopies) {
        let snapshot = content_snapshot(snapshot, views);
        for moved in self.moves.iter().rev() {
            if snapshot == content_snapshot(&moved.before, views) {
                self.location = moved.old.clone();
                break;
            }
            if snapshot == content_snapshot(&moved.after, views) {
                self.location = moved.new.clone();
                break;
            }
        }
    }
}

// Undo restores cached values without tracing the loop. Replay only candidate formulas on a clone,
// with cached values for other inputs, so reconciliation cannot change the real workbook or Calc.
pub(crate) fn trace_paths(workbook: &Workbook, calc: &Calc, candidates: &mut Vec<Key>) -> Calc {
    candidates.sort_unstable();
    candidates.dedup();
    let mut snapshot = workbook.clone();
    snapshot.calc.mode = CalcMode::Manual;
    let mut trace = Calc::new();
    trace.fixed_now = calc.fixed_now;
    trace.cells_changed(&mut snapshot, candidates);
    trace
}

fn live_paths(doc: &DocState, pending: &[Pending]) -> HashMap<Vec<Key>, Key> {
    let mut paths = HashMap::new();
    let mut untraced = HashSet::new();
    for &key in &doc.calc.circular {
        if let Some(path) = doc.calc.circular_path(key) {
            paths.insert(path.to_vec(), key);
        } else {
            untraced.insert(key);
        }
    }
    if !untraced.is_empty() {
        let mut candidates: Vec<_> = pending
            .iter()
            .filter(|item| item.doc == doc.uid)
            .filter_map(|item| item.location.as_ref()?.path.as_deref())
            .filter(|&path| !paths.contains_key(path) && path.iter().any(|key| untraced.contains(key)))
            .flatten()
            .copied()
            .collect();
        if !candidates.is_empty() {
            let trace = trace_paths(&doc.wb, &doc.calc, &mut candidates);
            for &key in &trace.circular {
                if let Some(path) = trace.circular_path(key)
                    && let Some(&representative) = path.iter().find(|&&key| untraced.contains(&key))
                {
                    paths.entry(path.to_vec()).or_insert(representative);
                }
            }
        }
    }
    paths
}

// The journal's Weak handles prevent reuse of these allocation addresses.
type ViewCopies = HashMap<*const Workbook, *const Workbook>;

fn content_snapshot(snapshot: &Weak<Workbook>, views: &ViewCopies) -> *const Workbook {
    let address = snapshot.as_ptr();
    views.get(&address).copied().unwrap_or(address)
}

pub(crate) fn surviving(docs: &[DocState], changes: &[Change]) -> Vec<String> {
    let mut pending: Vec<Pending> = Vec::new();
    let mut views = ViewCopies::new();
    for change in changes {
        match change {
            Change::Observed(item) => pending.push(Pending { doc: item.doc, location: Some(item.location.clone()), moves: Vec::new() }),
            Change::Structural(change) => pending.iter_mut().filter(|item| item.doc == change.doc).for_each(|item| item.remap(change)),
            Change::Restored { doc, snapshot } => pending.iter_mut().filter(|item| item.doc == *doc).for_each(|item| item.restore(snapshot, &views)),
            Change::ViewCopy { before, after } => {
                let content = content_snapshot(before, &views);
                views.insert(after.as_ptr(), content);
            }
        }
    }

    let mut by_doc = HashMap::new();
    let mut reported = HashSet::new();
    pending
        .iter()
        .filter_map(|item| {
            let location = item.location.as_ref()?;
            let (doc, paths) = by_doc
                .entry(item.doc)
                .or_insert_with(|| {
                    let doc = docs.iter().find(|doc| doc.uid == item.doc)?;
                    Some((doc, live_paths(doc, &pending)))
                })
                .as_ref()?;
            let key = match location.path.as_deref() {
                Some(path) => paths.get(path).copied(),
                None => doc.calc.circular.contains(&location.representative).then_some(location.representative),
            }?;
            let (sheet, cell) = key;
            let sheet = doc.wb.sheet(sheet)?;
            reported.insert((item.doc, key)).then(|| format!("{}!{}", gridcraft_formula::quote_sheet(&sheet.name), cell.a1()))
        })
        .collect()
}
