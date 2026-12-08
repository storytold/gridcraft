//! GridCraft live-collaboration adapter: the app side of the RFC-0020 contracts.
//!
//! The transport and the authoritative session live elsewhere; this crate owns the document
//! seam. A [`ChangeSet`] is the unit of collaboration, ordered by a monotonically increasing
//! version: [`Replica::author`] writes one, [`Replica::apply_remote`] applies another replica's
//! set, and both run through the same `Document::apply_ops` path, so the result does not depend
//! on who applied it. Sheets are addressed by a session-stable [`SheetKey`], not by name or
//! index, and a rename therefore cannot retarget a concurrent edit.
//!
//! Only what the first increment needs is here: cell writes, merges and unmerges, sheet rename and
//! add. Row/column insertion, sheet delete and move come with the next increments; presence,
//! roles and the session traits arrive with the `craft-libs` contracts. Until those land this is a
//! preliminary surface, not a pin (see `docs/collab/adapters.md`).
//!
//! Every change set is applied to a copy of the workbook and committed only if all of its
//! operations succeed, so a rejected set leaves the document untouched. Formula results are
//! recalculated after each commit with [`gridcraft_calc::Calc`]; whole-workbook recalculation is
//! deliberate until the ordered session owns incremental recalculation.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::sync::Arc;

use gridcraft_calc::Calc;
use gridcraft_core::parse::parse_input;
use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_formula::adjust;
use gridcraft_model::{Cell, CellPicture, Formula, Sheet, Workbook};
use serde::{Deserialize, Serialize};

/// The largest merged area this increment will clear. Excel allows bigger areas, but clearing
/// them cell by cell is the expensive part of a merge, and the server contract bounds work.
pub const MERGE_CELL_LIMIT: u64 = 1_000_000;

/// A sheet's identity for the lifetime of a session.
///
/// The workbook model has a runtime `SheetUid`, but two replicas get different ones for the same
/// sheet. The session assigns the key once (the initial sheets are keyed by their position) and
/// every change set carries it, so a rename or a reorder cannot retarget an edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SheetKey(pub u64);

/// What a participant may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Viewer,
    Editor,
    Owner,
}

/// Why a change set exists. An undo or redo is itself an ordered change set, so the room applies
/// it like any other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    Edit,
    Undo,
    Redo,
}

/// What a cell write means.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CellInput {
    /// Text as it would be typed into the formula bar. A leading `=` makes it a formula;
    /// everything else is parsed as a value by [`gridcraft_core::parse::parse_input`].
    Auto(String),
    /// Remove the content, keeping the cell's style (Excel's Delete).
    Blank,
}

/// One operation in a change set.
///
/// [`Op::RestoreCell`] is written by [`Replica::undo`] and [`Replica::redo`] only; a caller
/// submitting one gets [`EditError::ReservedOp`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Op {
    Cell {
        sheet: SheetKey,
        at: CellRef,
        input: CellInput,
    },
    Merge {
        sheet: SheetKey,
        range: RangeRef,
    },
    Unmerge {
        sheet: SheetKey,
        range: RangeRef,
    },
    RenameSheet {
        sheet: SheetKey,
        name: String,
    },
    AddSheet {
        key: SheetKey,
        name: String,
    },
    RestoreCell {
        sheet: SheetKey,
        at: CellRef,
        cell: Option<Cell>,
        #[serde(default)]
        picture: Option<Arc<CellPicture>>,
    },
}

/// The ordered unit of collaboration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    /// The document version this set produces. Each replica applies `version == held + 1`.
    pub version: u64,
    /// Who wrote it. Undo and redo are per actor.
    pub actor: String,
    #[serde(default)]
    pub origin: Origin,
    pub ops: Vec<Op>,
}

/// What applying a change set did.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    /// The version the document holds afterwards.
    pub version: u64,
    /// Cells whose content the set wrote or cleared. Dependents recalculated by the commit are not
    /// listed; read their values from the workbook.
    pub changed: Vec<(SheetKey, CellRef)>,
    /// The set renamed, added, merged or unmerged, so the document's shape changed.
    pub structural: bool,
    /// The set had already been applied (a replay after reconnect); nothing changed.
    pub duplicate: bool,
}

/// Why a change set cannot be applied.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApplyError {
    #[error("the document has no sheet with key {0:?}")]
    UnknownSheet(SheetKey),
    #[error("sheet key {0:?} is already in use")]
    SheetKeyInUse(SheetKey),
    #[error("a sheet name must not be blank")]
    BlankSheetName,
    #[error("sheet name {name:?} is not allowed: {why}")]
    SheetName { name: String, why: String },
    #[error("the workbook structure is protected")]
    ProtectedStructure,
    #[error("a merged range must cover more than one cell")]
    SingleCellMerge,
    #[error("a merged range can cover at most 1,000,000 cells")]
    MergeTooLarge,
    #[error("cell {0} is outside the sheet")]
    InvalidCell(CellRef),
    #[error("range {0} is outside the sheet")]
    InvalidRange(RangeRef),
    #[error("version gap: the document is at {current}, the change set is {got}")]
    VersionGap { current: u64, got: u64 },
}

/// Why a local edit failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("a viewer cannot edit a shared workbook")]
    Viewer,
    #[error("there is nothing to undo")]
    NothingToUndo,
    #[error("there is nothing to redo")]
    NothingToRedo,
    #[error("cell {at} on sheet {sheet:?} changed on another replica")]
    CellChanged { sheet: SheetKey, at: CellRef },
    #[error("undo and redo operations are built by the replica, not by a caller")]
    ReservedOp,
    #[error(transparent)]
    Apply(#[from] ApplyError),
}

/// A workbook plus the session map from [`SheetKey`] to sheet index and the version it holds.
#[derive(Clone, Debug)]
pub struct Document {
    wb: Workbook,
    keys: Vec<SheetKey>,
    version: u64,
}

impl Document {
    pub fn new(wb: Workbook) -> Document {
        let keys = (0..wb.sheets.len()).map(|i| SheetKey(i as u64)).collect();
        Document { wb, keys, version: 0 }
    }

    pub fn workbook(&self) -> &Workbook {
        &self.wb
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn sheet_keys(&self) -> &[SheetKey] {
        &self.keys
    }

    /// The key for a sheet name, case-insensitively as the workbook resolves it.
    pub fn sheet_key(&self, name: &str) -> Option<SheetKey> {
        self.wb.sheet_index(name).and_then(|i| self.keys.get(i).copied())
    }

    pub fn sheet_key_at(&self, index: usize) -> Option<SheetKey> {
        self.keys.get(index).copied()
    }

    pub fn sheet_name(&self, key: SheetKey) -> Option<&str> {
        self.wb.sheet(self.index(key)?).map(|sheet| sheet.name.as_str())
    }

    /// A key for a newly added sheet. Only the author of the add chooses it; every replica receives
    /// it in the change set.
    pub fn next_sheet_key(&self) -> SheetKey {
        SheetKey(self.keys.iter().map(|key| key.0).max().map_or(0, |max| max.saturating_add(1)))
    }

    /// A cell's value, or [`Value::Empty`] when the cell is blank.
    pub fn value(&self, key: SheetKey, a1: &str) -> Option<Value> {
        let at = CellRef::parse(a1)?;
        let sheet = self.wb.sheet(self.index(key)?)?;
        Some(sheet.value(at))
    }

    pub fn cell(&self, key: SheetKey, at: CellRef) -> Option<&Cell> {
        self.wb.sheet(self.index(key)?).and_then(|sheet| sheet.cell(at))
    }

    fn picture(&self, key: SheetKey, at: CellRef) -> Option<Arc<CellPicture>> {
        self.wb.sheet(self.index(key)?).and_then(|sheet| sheet.cell_pictures.get(&at).cloned())
    }

    fn index(&self, key: SheetKey) -> Option<usize> {
        self.keys.iter().position(|known| *known == key)
    }

    fn apply_ops(&mut self, version: u64, ops: &[Op]) -> Result<Applied, ApplyError> {
        let mut wb = self.wb.clone();
        let mut keys = self.keys.clone();
        let mut changed = Vec::new();
        let mut structural = false;
        for op in ops {
            match op {
                Op::Cell { sheet, at, input } => {
                    let index = sheet_index(&keys, *sheet)?;
                    write_cell(&mut wb, *sheet, index, *at, input)?;
                    changed.push((*sheet, *at));
                }
                Op::Merge { sheet, range } => {
                    let index = sheet_index(&keys, *sheet)?;
                    let cleared = merge(&mut wb, *sheet, index, *range)?;
                    changed.extend(cleared.into_iter().map(|at| (*sheet, at)));
                    structural = true;
                }
                Op::Unmerge { sheet, range } => {
                    let index = sheet_index(&keys, *sheet)?;
                    unmerge(&mut wb, *sheet, index, *range)?;
                    structural = true;
                }
                Op::RenameSheet { sheet, name } => {
                    let index = sheet_index(&keys, *sheet)?;
                    rename_sheet(&mut wb, *sheet, index, name)?;
                    structural = true;
                }
                Op::AddSheet { key, name } => {
                    add_sheet(&mut wb, &mut keys, *key, name)?;
                    structural = true;
                }
                Op::RestoreCell { sheet, at, cell, picture } => {
                    let index = sheet_index(&keys, *sheet)?;
                    restore_cell(&mut wb, *sheet, index, *at, cell, picture)?;
                    changed.push((*sheet, *at));
                }
            }
        }
        let mut calc = Calc::default();
        calc.recalc_all(&mut wb);
        self.wb = wb;
        self.keys = keys;
        self.version = version;
        Ok(Applied { version, changed, structural, duplicate: false })
    }
}

/// One engine [`gridcraft_model::Workbook`] kept in step with an ordered session.
#[derive(Clone, Debug)]
pub struct Replica {
    actor: String,
    role: Role,
    doc: Document,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

/// The cell states one undoable change set touched. `before`/`after` are normalised (a formula
/// keeps its text but not its parsed tree) so replicas compare equal after a wire round trip.
#[derive(Clone, Debug)]
struct Step {
    states: Vec<CellState>,
}

#[derive(Clone, Debug)]
struct CellState {
    sheet: SheetKey,
    at: CellRef,
    before: Option<Cell>,
    /// The picture `set_cell` removes when the edit replaces the cell. It is not part of the
    /// [`Cell`], so undo has to carry it separately or the picture is lost.
    before_picture: Option<Arc<CellPicture>>,
    after: Option<Cell>,
    /// A peer has written this cell since the step was recorded, even if the value it holds now
    /// happens to equal the recorded one again.
    peer_touched: bool,
}

/// A cell as it was before one operation of a local edit.
#[derive(Clone, Debug)]
struct Snapshot {
    sheet: SheetKey,
    at: CellRef,
    cell: Option<Cell>,
    picture: Option<Arc<CellPicture>>,
}

impl Replica {
    pub fn new(actor: impl Into<String>, role: Role, workbook: Workbook) -> Replica {
        Replica { actor: actor.into(), role, doc: Document::new(workbook), undo: Vec::new(), redo: Vec::new() }
    }

    /// An empty single-sheet workbook, the state a replica joins a session with.
    pub fn blank(actor: impl Into<String>, role: Role) -> Replica {
        Replica::new(actor, role, Workbook::new())
    }

    pub fn actor(&self) -> &str {
        &self.actor
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn workbook(&self) -> &Workbook {
        self.doc.workbook()
    }

    pub fn version(&self) -> u64 {
        self.doc.version()
    }

    pub fn value(&self, sheet: SheetKey, a1: &str) -> Option<Value> {
        self.doc.value(sheet, a1)
    }

    pub fn sheet_name(&self, sheet: SheetKey) -> Option<&str> {
        self.doc.sheet_name(sheet)
    }

    pub fn sheet_key(&self, name: &str) -> Option<SheetKey> {
        self.doc.sheet_key(name)
    }

    pub fn next_sheet_key(&self) -> SheetKey {
        self.doc.next_sheet_key()
    }

    /// Writes this replica's next change set: it is applied locally and returned for the room to
    /// broadcast. A viewer is refused here; a remote viewer still receives what others write
    /// through [`Replica::apply_remote`].
    pub fn author(&mut self, ops: Vec<Op>) -> Result<ChangeSet, EditError> {
        if self.role == Role::Viewer {
            return Err(EditError::Viewer);
        }
        if ops.iter().any(is_reserved) {
            return Err(EditError::ReservedOp);
        }
        let undoable = !ops.is_empty() && ops.iter().all(|op| matches!(op, Op::Cell { .. }));
        let before = if undoable { self.capture(&ops) } else { Vec::new() };
        let version = self.doc.version().saturating_add(1);
        let applied = self.doc.apply_ops(version, &ops)?;
        self.redo.clear();
        if undoable {
            let states = before
                .into_iter()
                .map(|snapshot| CellState {
                    sheet: snapshot.sheet,
                    at: snapshot.at,
                    before: snapshot.cell,
                    before_picture: snapshot.picture,
                    after: normalize(self.doc.cell(snapshot.sheet, snapshot.at).cloned()),
                    peer_touched: false,
                })
                .collect();
            self.undo.push(Step { states });
        } else if applied.structural {
            // Structural edits are not undoable in this increment; they start a new history.
            self.undo.clear();
        }
        Ok(ChangeSet { version, actor: self.actor.clone(), origin: Origin::Edit, ops })
    }

    /// Applies an ordered change set from another replica (or its own echoed one). A version at or
    /// below the document's is a replay and does nothing; a gap is refused rather than filled by
    /// guessing.
    pub fn apply_remote(&mut self, change: &ChangeSet) -> Result<Applied, ApplyError> {
        if change.version <= self.doc.version() {
            return Ok(Applied { version: self.doc.version(), changed: Vec::new(), structural: false, duplicate: true });
        }
        if change.version != self.doc.version().saturating_add(1) {
            return Err(ApplyError::VersionGap { current: self.doc.version(), got: change.version });
        }
        let applied = self.doc.apply_ops(change.version, &change.ops)?;
        // Any remote write invalidates this actor's redo: the state it would return to is gone.
        self.redo.clear();
        if applied.structural {
            // A remote rename retargets the references saved in history (a formula that named the
            // old sheet would come back as `#REF!`), and a merge or unmerge clears cells a step
            // holds. Like a local structural author, a remote structural set starts a new history.
            self.undo.clear();
        } else if change.actor != self.actor {
            // Equal final content is not proof that nobody touched the cell: a peer may have
            // written it and written the actor's value back. Remember the touch in the step.
            for (sheet, at) in &applied.changed {
                for state in self.undo.iter_mut().flat_map(|step| step.states.iter_mut()) {
                    if state.sheet == *sheet && state.at == *at {
                        state.peer_touched = true;
                    }
                }
            }
        }
        Ok(applied)
    }

    /// Undoes this actor's last cell write as a new ordered change set. Undo is refused when a
    /// peer has written one of the cells since, so an undo never silently drops someone else's
    /// edit. Structural edits are not undoable yet.
    pub fn undo(&mut self) -> Result<ChangeSet, EditError> {
        if self.role == Role::Viewer {
            return Err(EditError::Viewer);
        }
        let Some(mut step) = self.undo.pop() else {
            return Err(EditError::NothingToUndo);
        };
        let conflict = step.states.iter().find_map(|state| {
            let current = normalize(self.doc.cell(state.sheet, state.at).cloned());
            (state.peer_touched || !same_content(&current, &state.after)).then_some((state.sheet, state.at))
        });
        if let Some((sheet, at)) = conflict {
            self.undo.push(step);
            return Err(EditError::CellChanged { sheet, at });
        }
        let ops: Vec<Op> = step
            .states
            .iter()
            .map(|state| Op::RestoreCell { sheet: state.sheet, at: state.at, cell: state.before.clone(), picture: state.before_picture.clone() })
            .collect();
        let version = self.doc.version().saturating_add(1);
        match self.doc.apply_ops(version, &ops) {
            Ok(_) => {
                // The restore is now the newest write of these cells; an older peer touch no
                // longer says anything about the state redo would return to.
                for state in &mut step.states {
                    state.peer_touched = false;
                }
                self.redo.push(step);
                Ok(ChangeSet { version, actor: self.actor.clone(), origin: Origin::Undo, ops })
            }
            Err(error) => {
                self.undo.push(step);
                Err(EditError::Apply(error))
            }
        }
    }

    /// Puts the last undone step back as a new ordered change set, under the same conflict rule.
    pub fn redo(&mut self) -> Result<ChangeSet, EditError> {
        if self.role == Role::Viewer {
            return Err(EditError::Viewer);
        }
        let Some(mut step) = self.redo.pop() else {
            return Err(EditError::NothingToRedo);
        };
        let conflict = step.states.iter().find_map(|state| {
            let current = normalize(self.doc.cell(state.sheet, state.at).cloned());
            (state.peer_touched || !same_content(&current, &state.before)).then_some((state.sheet, state.at))
        });
        if let Some((sheet, at)) = conflict {
            self.redo.push(step);
            return Err(EditError::CellChanged { sheet, at });
        }
        let ops: Vec<Op> =
            step.states.iter().map(|state| Op::RestoreCell { sheet: state.sheet, at: state.at, cell: state.after.clone(), picture: None }).collect();
        let version = self.doc.version().saturating_add(1);
        match self.doc.apply_ops(version, &ops) {
            Ok(_) => {
                for state in &mut step.states {
                    state.peer_touched = false;
                }
                self.undo.push(step);
                Ok(ChangeSet { version, actor: self.actor.clone(), origin: Origin::Redo, ops })
            }
            Err(error) => {
                self.redo.push(step);
                Err(EditError::Apply(error))
            }
        }
    }

    fn capture(&self, ops: &[Op]) -> Vec<Snapshot> {
        let mut out: Vec<Snapshot> = Vec::new();
        for op in ops {
            if let Op::Cell { sheet, at, .. } = op
                && !out.iter().any(|known| known.sheet == *sheet && known.at == *at)
            {
                out.push(Snapshot {
                    sheet: *sheet,
                    at: *at,
                    cell: normalize(self.doc.cell(*sheet, *at).cloned()),
                    picture: self.doc.picture(*sheet, *at),
                });
            }
        }
        out
    }
}

fn is_reserved(op: &Op) -> bool {
    matches!(op, Op::RestoreCell { .. })
}

fn normalize(cell: Option<Cell>) -> Option<Cell> {
    cell.map(normalize_cell)
}

fn normalize_cell(mut cell: Cell) -> Cell {
    if let Some(formula) = cell.formula.take() {
        let mut plain = (*formula).clone();
        plain.expr = None;
        cell.formula = Some(Arc::new(plain));
    }
    cell
}

/// Whether two snapshots hold the same content, not just the same cached result.
///
/// A formula's or a Python cell's `value` is a cache: a peer's edit to a precedent recalculates it
/// without touching the cell, so comparing values would refuse an undo nobody conflicted with.
fn same_content(current: &Option<Cell>, recorded: &Option<Cell>) -> bool {
    match (current, recorded) {
        (None, None) => true,
        (Some(current), Some(recorded)) => comparable(current) == comparable(recorded),
        _ => false,
    }
}

fn comparable(cell: &Cell) -> Cell {
    let mut cell = normalize_cell(cell.clone());
    if cell.formula.is_some() || cell.py.is_some() {
        cell.value = Value::Empty;
    }
    cell
}

fn sheet_index(keys: &[SheetKey], key: SheetKey) -> Result<usize, ApplyError> {
    keys.iter().position(|known| *known == key).ok_or(ApplyError::UnknownSheet(key))
}

fn validate_range(range: RangeRef) -> Result<(), ApplyError> {
    // `RangeRef` deserialisation does not order its endpoints, and `count`/`iter_range` subtract
    // rows and columns without checking, so a reversed pair would underflow before any bound test.
    let ordered = range.start.row <= range.end.row && range.start.col <= range.end.col;
    if ordered && range.start.is_valid() && range.end.is_valid() { Ok(()) } else { Err(ApplyError::InvalidRange(range)) }
}

fn write_cell(wb: &mut Workbook, key: SheetKey, index: usize, at: CellRef, input: &CellInput) -> Result<(), ApplyError> {
    if !at.is_valid() {
        return Err(ApplyError::InvalidCell(at));
    }
    let system = wb.date_system;
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    let style = sheet.style_id(at);
    match input {
        CellInput::Blank => {
            if let Some(mut cell) = sheet.cells.get(at).cloned() {
                cell.clear_content();
                sheet.set_cell(at, cell);
            } else {
                let _ = sheet.remove_cell(at);
            }
        }
        CellInput::Auto(text) => {
            if text.starts_with('=') {
                let formula = Formula::new(text);
                sheet.set_cell(at, Cell { value: Value::Empty, formula: Some(Arc::new(formula)), style, py: None });
            } else {
                let parsed = parse_input(text, system);
                sheet.set_cell(at, Cell { value: parsed.value, formula: None, style, py: None });
            }
        }
    }
    Ok(())
}

fn restore_cell(
    wb: &mut Workbook,
    key: SheetKey,
    index: usize,
    at: CellRef,
    cell: &Option<Cell>,
    picture: &Option<Arc<CellPicture>>,
) -> Result<(), ApplyError> {
    if !at.is_valid() {
        return Err(ApplyError::InvalidCell(at));
    }
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    match cell {
        Some(cell) => sheet.set_cell(at, cell.clone()),
        None => {
            let _ = sheet.remove_cell(at);
        }
    }
    if let Some(picture) = picture {
        sheet.set_picture(at, Arc::clone(picture));
    }
    Ok(())
}

fn merge(wb: &mut Workbook, key: SheetKey, index: usize, range: RangeRef) -> Result<Vec<CellRef>, ApplyError> {
    validate_range(range)?;
    if range.is_single() {
        return Err(ApplyError::SingleCellMerge);
    }
    if range.count() > MERGE_CELL_LIMIT {
        return Err(ApplyError::MergeTooLarge);
    }
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    sheet.clear_spill(range);
    sheet.merges.retain(|merge| !merge.intersects(&range));
    sheet.merges.push(range);
    let cleared: Vec<CellRef> = sheet.cells.iter_range(range).map(|(at, _)| at).filter(|at| *at != range.start).collect();
    for at in &cleared {
        if let Some(mut cell) = sheet.cells.get(*at).cloned() {
            cell.clear_content();
            sheet.set_cell(*at, cell);
        }
    }
    Ok(cleared)
}

fn unmerge(wb: &mut Workbook, key: SheetKey, index: usize, range: RangeRef) -> Result<(), ApplyError> {
    validate_range(range)?;
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    sheet.merges.retain(|merge| !merge.intersects(&range));
    Ok(())
}

fn rename_sheet(wb: &mut Workbook, key: SheetKey, index: usize, name: &str) -> Result<(), ApplyError> {
    if wb.protected_structure {
        return Err(ApplyError::ProtectedStructure);
    }
    let old = wb.sheet(index).ok_or(ApplyError::UnknownSheet(key))?.name.clone();
    let name = name.trim();
    if name.is_empty() {
        return Err(ApplyError::BlankSheetName);
    }
    if old == name {
        return Ok(());
    }
    wb.check_sheet_name(name, Some(index)).map_err(|why| ApplyError::SheetName { name: name.to_string(), why })?;
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    sheet.name = name.to_string();
    for sheet_index in 0..wb.sheets.len() {
        let formulas: Vec<(CellRef, Arc<Formula>)> = wb
            .sheet(sheet_index)
            .map(|sheet| sheet.cells.iter().filter_map(|(at, cell)| cell.formula.clone().map(|formula| (at, formula))).collect())
            .unwrap_or_default();
        let Some(sheet) = wb.sheet_mut(sheet_index) else { continue };
        for (at, formula) in formulas {
            let Some(expr) = formula.expr() else { continue };
            let renamed = adjust::rename_sheet(expr, &old, name);
            if gridcraft_formula::print(&renamed) == formula.text {
                continue;
            }
            let mut next = Formula::from_expr(renamed);
            next.array = formula.array;
            next.dynamic = formula.dynamic;
            if let Some(cell) = sheet.cells.get_mut(at) {
                cell.formula = Some(Arc::new(next));
            }
        }
    }
    for defined in wb.names.iter_mut() {
        if let Ok(expr) = gridcraft_formula::parse_name(&defined.formula) {
            defined.formula = gridcraft_formula::print(&adjust::rename_sheet(expr, &old, name));
        }
    }
    Ok(())
}

fn add_sheet(wb: &mut Workbook, keys: &mut Vec<SheetKey>, key: SheetKey, name: &str) -> Result<(), ApplyError> {
    if wb.protected_structure {
        return Err(ApplyError::ProtectedStructure);
    }
    if keys.contains(&key) {
        return Err(ApplyError::SheetKeyInUse(key));
    }
    let name = name.trim();
    if name.is_empty() {
        return Err(ApplyError::BlankSheetName);
    }
    wb.check_sheet_name(name, None).map_err(|why| ApplyError::SheetName { name: name.to_string(), why })?;
    wb.sheets.push(Arc::new(Sheet::new(name)));
    keys.push(key);
    Ok(())
}
