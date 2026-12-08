//! GridCraft live-collaboration adapter: the app side of the RFC-0020 contracts.
//!
//! The transport and the authoritative session live elsewhere; this crate owns the document
//! seam. A [`ChangeSet`] is the unit of collaboration, ordered by a monotonically increasing
//! version: [`Replica::author`] writes one, [`Replica::apply_remote`] applies another replica's
//! set, and both run through the same `Document::apply_ops` path, so the result does not depend
//! on who applied it. Sheets are addressed by a session-stable [`SheetKey`], not by name or
//! index, and a rename therefore cannot retarget a concurrent edit.
//!
//! This is the fifth increment: cell writes, merges and unmerges, sheet rename/add/delete/move,
//! row/column insertion and deletion, ephemeral presence, the relay's authoritative role check, a
//! `.xlsx` commit and reconnect catch-up, and the structural limits closed or refused by name.
//! A line edit moves floating objects, PivotTables, table columns and Python `xl("…")` literals
//! through the same model rule the app's commands use, so the collaborative path and the command
//! path produce one document. What cannot be carried faithfully is refused: kept form controls and
//! embedded objects (their anchors live in raw file XML) and a Python rewrite that would not fit a
//! cell raise [`ApplyError::Unsupported`], and a structural image recorded at or after the set that
//! carries it raises [`ApplyError::Stale`].
//!
//! A structural set is undoable through a document image: the engine cannot invert a deleted row
//! cell by cell, so a structural step records the workbook before and after it and restores the
//! image only while the document still holds exactly the state that step produced. Kept file
//! content and a sheet's file id never cross the wire; the receiver keeps its own by [`SheetKey`].
//! Presence never enters the document, and a viewer is refused by [`Room::submit`] even when it
//! bypasses the local gate in [`Replica::author`]. The transport stays behind the `craft-libs`
//! session contract; until those contracts land this is a preliminary surface, not a pin (see
//! `docs/collab/adapters.md`).
//!
//! Every change set is applied to a copy of the workbook and committed only if all of its
//! operations succeed, so a rejected set leaves the document untouched. Formula results are
//! recalculated after each commit with [`gridcraft_calc::Calc`]; whole-workbook recalculation is
//! deliberate until the ordered session owns incremental recalculation.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use gridcraft_calc::Calc;
use gridcraft_core::parse::parse_input;
use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value};
use gridcraft_formula::adjust;
use gridcraft_model::{Cell, CellPicture, Formula, Sheet, Visibility, Workbook};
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

impl Role {
    /// Whether the role may submit a change set. The relay checks the same rule, so a client that
    /// bypasses its local gate still cannot write.
    pub fn can_write(self) -> bool {
        !matches!(self, Role::Viewer)
    }
}

/// One kind of ephemeral presence state. Presence is latest-wins per peer and kind, is never
/// persisted and never enters the document (ADR-0006, RFC-0020).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PresenceKind {
    /// The sheet the peer is looking at.
    ActiveSheet,
    /// The peer's cell cursor.
    Cursor,
    /// The peer's selected range.
    Selection,
    /// The part of the sheet the peer can see: its top-left cell and its size in cells.
    Viewport,
}

/// The app-level presence payload, bounded by the transport (≤2 KiB, ADR-0006). The variant fixes
/// the [`PresenceKind`], so a peer cannot store a cursor under the selection key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresenceValue {
    Sheet(SheetKey),
    Cursor(CellRef),
    Selection(RangeRef),
    Viewport { top: CellRef, rows: u32, cols: u32 },
}

impl PresenceValue {
    pub fn kind(&self) -> PresenceKind {
        match self {
            PresenceValue::Sheet(_) => PresenceKind::ActiveSheet,
            PresenceValue::Cursor(_) => PresenceKind::Cursor,
            PresenceValue::Selection(_) => PresenceKind::Selection,
            PresenceValue::Viewport { .. } => PresenceKind::Viewport,
        }
    }
}

/// Ephemeral presence for every peer in a room, one latest value per peer and kind.
///
/// A joining peer is handed the current table; a leave or a closed socket removes the peer at
/// once, and [`Presence::expire`] drops a peer that has been silent for the TTL. Nothing here is
/// serialised into a [`ChangeSet`] or a [`DocumentImage`], and announcing never changes the
/// document version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Presence {
    peers: BTreeMap<String, BTreeMap<PresenceKind, PresenceValue>>,
    seen: BTreeMap<String, u64>,
}

impl Presence {
    /// Store the peer's latest value of the value's kind, replacing the previous one.
    pub fn announce(&mut self, peer: &str, value: PresenceValue) {
        self.peers.entry(peer.to_owned()).or_default().insert(value.kind(), value);
    }

    /// Record that the peer sent a frame at `now` (a caller-supplied tick; presence has no clock
    /// of its own so tests stay deterministic).
    pub fn touch(&mut self, peer: &str, now: u64) {
        self.seen.insert(peer.to_owned(), now);
    }

    /// Drop every peer whose last frame is at least `ttl` ticks old.
    pub fn expire(&mut self, now: u64, ttl: u64) {
        let stale: Vec<String> = self.seen.iter().filter(|(_, seen)| now.saturating_sub(**seen) >= ttl).map(|(peer, _)| peer.to_owned()).collect();
        for peer in stale {
            self.leave(&peer);
        }
    }

    /// The peer left or its connection closed: forget it immediately (ADR-0006).
    pub fn leave(&mut self, peer: &str) {
        self.peers.remove(peer);
        self.seen.remove(peer);
    }

    pub fn get(&self, peer: &str, kind: PresenceKind) -> Option<&PresenceValue> {
        self.peers.get(peer).and_then(|kinds| kinds.get(&kind))
    }

    /// Every peer with any presence state, in stable order.
    pub fn peers(&self) -> Vec<&str> {
        self.peers.keys().map(String::as_str).collect()
    }

    /// The state a joining peer receives: what every other peer has, never its own stale entries.
    pub fn snapshot_for(&self, joining: &str) -> Vec<(String, PresenceValue)> {
        self.peers
            .iter()
            .filter(|(peer, _)| peer.as_str() != joining)
            .flat_map(|(peer, kinds)| kinds.values().map(|value| (peer.clone(), value.clone())))
            .collect()
    }
}

/// The authoritative relay seam: session identities and roles, plus the ephemeral presence it
/// fans out.
///
/// RFC-0020 and ADR-0008 put the write check on the relay, not on the client: a role comes from
/// the session (the JWT `sub` and `role`), the author of a change set is assigned here from the
/// session and never taken from the set, and a viewer is refused even if it bypasses
/// [`Replica::author`]. The real relay lives behind the `craft-libs` session trait; this in-process
/// room is the conformance double for the adapter side.
#[derive(Clone, Debug, Default)]
pub struct Room {
    roles: BTreeMap<String, Role>,
    presence: Presence,
}

impl Room {
    pub fn new() -> Room {
        Room::default()
    }

    /// Admit a peer with the role the server read from its token.
    pub fn join(&mut self, actor: impl Into<String>, role: Role) {
        self.roles.insert(actor.into(), role);
    }

    /// Change a peer's role. ADR-0008: a role changes only with a new token, so the caller decides
    /// when the session is re-issued; this room only stores the result.
    pub fn grant(&mut self, actor: impl Into<String>, role: Role) {
        self.join(actor, role);
    }

    /// Revoke all access: writes are refused and the peer's presence disappears.
    pub fn revoke(&mut self, actor: &str) {
        self.roles.remove(actor);
        self.presence.leave(actor);
    }

    pub fn role(&self, actor: &str) -> Option<Role> {
        self.roles.get(actor).copied()
    }

    pub fn presence(&self) -> &Presence {
        &self.presence
    }

    /// Latest-wins presence from any admitted peer, viewers included (ADR-0006).
    pub fn announce(&mut self, actor: &str, value: PresenceValue) -> Result<(), ApplyError> {
        if !self.roles.contains_key(actor) {
            return Err(ApplyError::NotInSession(actor.to_owned()));
        }
        self.presence.announce(actor, value);
        Ok(())
    }

    /// The presence a joining peer is handed; a viewer may ask for it too.
    pub fn snapshot_for(&self, actor: &str) -> Result<Vec<(String, PresenceValue)>, ApplyError> {
        if !self.roles.contains_key(actor) {
            return Err(ApplyError::NotInSession(actor.to_owned()));
        }
        Ok(self.presence.snapshot_for(actor))
    }

    /// Admit a change set as `session`, the identity the relay read from the token.
    ///
    /// The author field is overwritten from the session, a viewer is refused with
    /// [`ApplyError::Forbidden`], and a reserved undo/redo op is refused even from an editor. The
    /// returned set is what the relay broadcasts; the adapter applies it through
    /// [`Replica::apply_remote`].
    pub fn submit(&mut self, session: &str, change: ChangeSet) -> Result<ChangeSet, ApplyError> {
        let Some(role) = self.roles.get(session).copied() else {
            return Err(ApplyError::NotInSession(session.to_owned()));
        };
        if !role.can_write() {
            return Err(ApplyError::Forbidden(session.to_owned()));
        }
        if change.ops.iter().any(is_reserved) {
            return Err(ApplyError::ReservedOp);
        }
        let mut accepted = change;
        // ADR-0008 §7: the author comes from the token, not from the operation body.
        accepted.actor = session.to_owned();
        Ok(accepted)
    }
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

/// The two line axes of a sheet. Kept local so the wire form does not depend on a formula crate
/// type that has no serde representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Rows,
    Cols,
}

impl Axis {
    fn limit(self) -> u32 {
        match self {
            Axis::Rows => MAX_ROWS,
            Axis::Cols => MAX_COLS,
        }
    }

    fn adjust(self) -> adjust::Axis {
        match self {
            Axis::Rows => adjust::Axis::Rows,
            Axis::Cols => adjust::Axis::Cols,
        }
    }
}

/// The workbook and sheet keys at one point of a document's history.
///
/// A structural edit is not invertible cell by cell (a deleted row's content is gone, and an
/// insert rewrites references in other sheets), so undo stores the document image on both sides
/// of the step. Applying an image replaces the workbook wholesale; [`Replica::undo`] accepts that
/// only while the document still equals the step's `after` image, so a peer's later write is never
/// silently overwritten.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentImage {
    pub workbook: Workbook,
    pub keys: Vec<SheetKey>,
    /// The version the image was taken at. A set only ever carries a state from *before* it, so a
    /// receiver refuses an image recorded at or after its own version ([`ApplyError::Stale`]): an
    /// image cannot be the inverse of a document it has not happened to yet.
    #[serde(default)]
    pub version: u64,
}

/// One operation in a change set.
///
/// [`Op::RestoreCell`] and [`Op::RestoreStructure`] are written by [`Replica::undo`] and
/// [`Replica::redo`] only; a caller submitting one gets [`EditError::ReservedOp`].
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
    /// Insert `count` rows or columns before `at` (0-based).
    InsertLines {
        sheet: SheetKey,
        axis: Axis,
        at: u32,
        count: u32,
    },
    /// Delete `count` rows or columns starting at `at` (0-based).
    DeleteLines {
        sheet: SheetKey,
        axis: Axis,
        at: u32,
        count: u32,
    },
    /// Remove a sheet; references to it from other sheets become `#REF!`.
    DeleteSheet {
        sheet: SheetKey,
    },
    /// Move a sheet to `to` (0-based index in the order after removal, clamped to the last sheet).
    MoveSheet {
        sheet: SheetKey,
        to: u32,
    },
    RestoreCell {
        sheet: SheetKey,
        at: CellRef,
        cell: Option<Cell>,
        #[serde(default)]
        picture: Option<Arc<CellPicture>>,
    },
    /// Put a whole document image back; written by structural undo/redo only. Boxed because the
    /// image is far larger than every other variant.
    RestoreStructure {
        image: Box<DocumentImage>,
    },
}

impl Op {
    /// Whether the set changes the document's shape rather than only cell content.
    fn is_structural(&self) -> bool {
        !matches!(self, Op::Cell { .. } | Op::RestoreCell { .. })
    }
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

/// A saved `.xlsx` plus the session metadata that belongs beside it.
///
/// The cabinet stores only [`Commit::bytes`]; the version and the [`SheetKey`] order travel with
/// the file in the session envelope, so a peer that joins from a snapshot can keep addressing the
/// same sheets and replay only the sets after [`Commit::version`]. The key order cannot live inside
/// the workbook: the model has no stable sheet id, and a `.xlsx` handed to the cabinet must stay a
/// plain workbook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub version: u64,
    pub keys: Vec<SheetKey>,
    pub bytes: Vec<u8>,
}

/// Why a commit could not be written or read back.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommitError {
    #[error("the workbook could not be written as .xlsx: {0}")]
    Write(String),
    #[error("the .xlsx snapshot could not be read: {0}")]
    Read(String),
    #[error("the snapshot has {sheets} sheets but the session has {keys} keys")]
    KeyCount { sheets: usize, keys: usize },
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
    #[error("a line count must be at least one")]
    EmptyLines,
    #[error("inserting {count} lines at {at} would extend past the end of the sheet")]
    LinesPastEnd { at: u32, count: u32 },
    #[error("line {0} is outside the sheet")]
    InvalidLine(u32),
    #[error("a workbook must keep at least one visible sheet")]
    LastSheet,
    #[error("version gap: the document is at {current}, the change set is {got}")]
    VersionGap { current: u64, got: u64 },
    #[error("actor {0:?} is not in the session")]
    NotInSession(String),
    #[error("actor {0:?} has no write permission in this session")]
    Forbidden(String),
    #[error("undo and redo operations are built by the replica, not by a caller")]
    ReservedOp,
    #[error("the structural image records version {image} and cannot be applied by the change set at {set}")]
    Stale { image: u64, set: u64 },
    #[error("this change set cannot be carried faithfully: {0}")]
    Unsupported(String),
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
    #[error("the document changed after the structural edit, so its image no longer fits")]
    StructureChanged,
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

    /// The document as it stands, for a structural history step.
    pub fn image(&self) -> DocumentImage {
        DocumentImage { workbook: self.wb.clone(), keys: self.keys.clone(), version: self.version }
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
                Op::InsertLines { sheet, axis, at, count } => {
                    insert_lines(&mut wb, &keys, *sheet, *axis, *at, *count)?;
                    structural = true;
                }
                Op::DeleteLines { sheet, axis, at, count } => {
                    delete_lines(&mut wb, &keys, *sheet, *axis, *at, *count)?;
                    structural = true;
                }
                Op::DeleteSheet { sheet } => {
                    delete_sheet(&mut wb, &mut keys, *sheet)?;
                    structural = true;
                }
                Op::MoveSheet { sheet, to } => {
                    move_sheet(&mut wb, &mut keys, *sheet, *to)?;
                    structural = true;
                }
                Op::RestoreCell { sheet, at, cell, picture } => {
                    let index = sheet_index(&keys, *sheet)?;
                    restore_cell(&mut wb, *sheet, index, *at, cell, picture)?;
                    changed.push((*sheet, *at));
                }
                Op::RestoreStructure { image } => {
                    // An image is an absolute state. It can only be one the document has already
                    // been through, so an image recorded at or after this set is stale: it is not
                    // the inverse of anything the receiver holds.
                    if image.version >= version {
                        return Err(ApplyError::Stale { image: image.version, set: version });
                    }
                    let mut restored = image.workbook.clone();
                    // Kept file content and file ids are a local read of the file, not document
                    // state: they are not on the wire and an image cannot restore them. The
                    // receiver keeps its own per key, so applying a peer's structural step never
                    // drops unmodelled parts it holds.
                    keep_local_provenance(&mut restored, &image.keys, &wb, &keys);
                    wb = restored;
                    keys = image.keys.clone();
                    structural = true;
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

/// One undoable step: either the cell states a content-only set touched, or the document images a
/// structural set produced.
#[derive(Clone, Debug)]
enum Step {
    Cells(Vec<CellState>),
    Structure { before: Box<DocumentImage>, after: Box<DocumentImage> },
}

impl Step {
    fn cell_states(&mut self) -> Option<&mut Vec<CellState>> {
        match self {
            Step::Cells(states) => Some(states),
            Step::Structure { .. } => None,
        }
    }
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

    /// Join from a compacted snapshot: read the workbook back, keep the session's sheet keys and
    /// version, and recalculate so the caches match the formulas. A joiner starts without local
    /// history; a client that reconnects while holding its own replica uses [`Replica::reconnect`]
    /// instead and keeps the history it has.
    pub fn from_commit(actor: impl Into<String>, role: Role, commit: Commit) -> Result<Replica, CommitError> {
        let (mut wb, _) = gridcraft_xlsx::read_xlsx(&commit.bytes).map_err(|error| CommitError::Read(error.to_string()))?;
        if commit.keys.len() != wb.sheets.len() {
            return Err(CommitError::KeyCount { sheets: wb.sheets.len(), keys: commit.keys.len() });
        }
        let mut calc = Calc::default();
        calc.recalc_all(&mut wb);
        let mut doc = Document::new(wb);
        doc.keys = commit.keys;
        doc.version = commit.version;
        Ok(Replica { actor: actor.into(), role, doc, undo: Vec::new(), redo: Vec::new() })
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

    /// Save the current document as a `.xlsx` commit, with the session version and key order that
    /// the caller keeps beside the bytes. The cabinet receives only [`Commit::bytes`].
    pub fn commit(&self) -> Result<Commit, CommitError> {
        let bytes = gridcraft_xlsx::write_xlsx(&self.doc.wb).map_err(|error| CommitError::Write(error.to_string()))?;
        Ok(Commit { version: self.doc.version(), keys: self.doc.keys.clone(), bytes })
    }

    pub fn value(&self, sheet: SheetKey, a1: &str) -> Option<Value> {
        self.doc.value(sheet, a1)
    }

    pub fn sheet_name(&self, sheet: SheetKey) -> Option<&str> {
        self.doc.sheet_name(sheet)
    }

    /// The session's sheet-key order, as a commit or a peer sees it.
    pub fn sheet_keys(&self) -> &[SheetKey] {
        self.doc.sheet_keys()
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
        if !self.role.can_write() {
            return Err(EditError::Viewer);
        }
        if ops.iter().any(is_reserved) {
            return Err(EditError::ReservedOp);
        }
        let structural = ops.iter().any(Op::is_structural);
        let undoable = !ops.is_empty() && !structural;
        let before = if structural { Some(self.doc.image()) } else { None };
        let snapshots = if undoable { self.capture(&ops) } else { Vec::new() };
        let version = self.doc.version().saturating_add(1);
        self.doc.apply_ops(version, &ops)?;
        self.redo.clear();
        if structural {
            // A structural edit is recorded as an image pair: cells cannot express a deleted row,
            // and references in other sheets have already been rewritten.
            let before = before.unwrap_or_else(|| self.doc.image());
            let after = self.doc.image();
            self.undo.push(Step::Structure { before: Box::new(before), after: Box::new(after) });
        } else if undoable {
            let states = snapshots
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
            self.undo.push(Step::Cells(states));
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
            // old sheet would come back as `#REF!`), and an insert or delete moves the cells a
            // step holds. The local history no longer describes the document, so it starts over;
            // a local structural step survives a peer's content write and is refused by its image
            // if that write moved anything.
            self.undo.clear();
        } else if change.actor != self.actor {
            // Equal final content is not proof that nobody touched the cell: a peer may have
            // written it and written the actor's value back. Remember the touch in the step.
            for (sheet, at) in &applied.changed {
                for state in self.undo.iter_mut().flat_map(Step::cell_states).flatten() {
                    if state.sheet == *sheet && state.at == *at {
                        state.peer_touched = true;
                    }
                }
            }
        }
        Ok(applied)
    }

    /// Catch up after a reconnect: apply the ordered sets the room kept, in order.
    ///
    /// A set at or below the held version is a replay and changes nothing; the first gap stops the
    /// catch-up with [`ApplyError::VersionGap`], so the client never fills a hole by guessing. The
    /// local history survives, because this is the same replica, not a fresh join — a structural
    /// tail still clears it under the rules of [`Replica::apply_remote`].
    pub fn reconnect(&mut self, tail: &[ChangeSet]) -> Result<Vec<Applied>, ApplyError> {
        let mut applied = Vec::with_capacity(tail.len());
        for change in tail {
            applied.push(self.apply_remote(change)?);
        }
        Ok(applied)
    }

    /// Undoes this actor's last step as a new ordered change set. A cell step is refused when a
    /// peer has written one of its cells since; a structural step is refused unless the document
    /// still equals the image the step produced, so an undo never silently drops someone else's
    /// edit.
    pub fn undo(&mut self) -> Result<ChangeSet, EditError> {
        if !self.role.can_write() {
            return Err(EditError::Viewer);
        }
        let Some(mut step) = self.undo.pop() else {
            return Err(EditError::NothingToUndo);
        };
        let ops = match self.inverse(&step, true) {
            Ok(ops) => ops,
            Err(error) => {
                self.undo.push(step);
                return Err(error);
            }
        };
        let version = self.doc.version().saturating_add(1);
        match self.doc.apply_ops(version, &ops) {
            Ok(_) => {
                if let Step::Cells(states) = &mut step {
                    // The restore is now the newest write of these cells; an older peer touch no
                    // longer says anything about the state redo would return to.
                    for state in states {
                        state.peer_touched = false;
                    }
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

    /// Puts the last undone step back as a new ordered change set, under the same rules.
    pub fn redo(&mut self) -> Result<ChangeSet, EditError> {
        if !self.role.can_write() {
            return Err(EditError::Viewer);
        }
        let Some(mut step) = self.redo.pop() else {
            return Err(EditError::NothingToRedo);
        };
        let ops = match self.inverse(&step, false) {
            Ok(ops) => ops,
            Err(error) => {
                self.redo.push(step);
                return Err(error);
            }
        };
        let version = self.doc.version().saturating_add(1);
        match self.doc.apply_ops(version, &ops) {
            Ok(_) => {
                if let Step::Cells(states) = &mut step {
                    for state in states {
                        state.peer_touched = false;
                    }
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

    /// The operations that take the document from one side of `step` to the other: `undo` targets
    /// the recorded `before` state, redo the `after` one.
    fn inverse(&self, step: &Step, undo: bool) -> Result<Vec<Op>, EditError> {
        match step {
            Step::Cells(states) => {
                let mut ops = Vec::with_capacity(states.len());
                for state in states {
                    let current = normalize(self.doc.cell(state.sheet, state.at).cloned());
                    let (expected, target) = if undo { (&state.after, &state.before) } else { (&state.before, &state.after) };
                    if state.peer_touched || !same_content(&current, expected) {
                        return Err(EditError::CellChanged { sheet: state.sheet, at: state.at });
                    }
                    ops.push(Op::RestoreCell {
                        sheet: state.sheet,
                        at: state.at,
                        cell: target.clone(),
                        picture: if undo { state.before_picture.clone() } else { None },
                    });
                }
                Ok(ops)
            }
            Step::Structure { before, after } => {
                let (expected, target) = if undo { (after, before) } else { (before, after) };
                if !same_image(&self.doc.image(), expected) {
                    return Err(EditError::StructureChanged);
                }
                Ok(vec![Op::RestoreStructure { image: Box::new(target.as_ref().clone()) }])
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
    matches!(op, Op::RestoreCell { .. } | Op::RestoreStructure { .. })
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
    // A PivotChart keeps its `Sheet!PivotTable` link to this report; the link follows the rename
    // the way the app's Rename Sheet rewrites it.
    for sheet_index in 0..wb.sheets.len() {
        let Some(sheet) = wb.sheet_mut(sheet_index) else { continue };
        for chart in sheet.charts.iter_mut() {
            if let Some(link) = chart.pivot.as_deref() {
                chart.pivot = Some(retarget_pivot_link(link, &old, name));
            }
        }
    }
    // Chart series, a control's linked cell and a Python `xl("…")` literal name the sheet too.
    wb.rewrite_cell_links(|_, expr| adjust::rename_sheet(expr, &old, name));
    wb.rewrite_python_refs(&|_, expr| adjust::rename_sheet(expr, &old, name)).map_err(|error| ApplyError::Unsupported(error.to_string()))?;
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

fn insert_lines(wb: &mut Workbook, keys: &[SheetKey], key: SheetKey, axis: Axis, at: u32, count: u32) -> Result<(), ApplyError> {
    if wb.protected_structure {
        return Err(ApplyError::ProtectedStructure);
    }
    if count == 0 {
        return Err(ApplyError::EmptyLines);
    }
    let limit = axis.limit();
    if at >= limit {
        return Err(ApplyError::InvalidLine(at));
    }
    if at.checked_add(count).is_none_or(|end| end > limit) {
        return Err(ApplyError::LinesPastEnd { at, count });
    }
    let index = sheet_index(keys, key)?;
    let name = wb.sheet(index).ok_or(ApplyError::UnknownSheet(key))?.name.clone();
    check_kept_drawings(wb.sheet(index).ok_or(ApplyError::UnknownSheet(key))?)?;
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    match axis {
        Axis::Rows => sheet.cells.shift_rows(at, i64::from(count)),
        Axis::Cols => sheet.cells.shift_cols(at, i64::from(count)),
    }
    sheet.shift_features(axis.adjust(), at, count, true);
    rewrite_attached(wb, &name, &adjust::Edit::Insert { axis: axis.adjust(), at, count })
}

fn delete_lines(wb: &mut Workbook, keys: &[SheetKey], key: SheetKey, axis: Axis, at: u32, count: u32) -> Result<(), ApplyError> {
    if wb.protected_structure {
        return Err(ApplyError::ProtectedStructure);
    }
    if count == 0 {
        return Err(ApplyError::EmptyLines);
    }
    let limit = axis.limit();
    if at >= limit {
        return Err(ApplyError::InvalidLine(at));
    }
    // Deleting past the last line only removes up to the end of the sheet, as in the app.
    let count = count.min(limit - at);
    let index = sheet_index(keys, key)?;
    let name = wb.sheet(index).ok_or(ApplyError::UnknownSheet(key))?.name.clone();
    check_kept_drawings(wb.sheet(index).ok_or(ApplyError::UnknownSheet(key))?)?;
    let sheet = wb.sheet_mut(index).ok_or(ApplyError::UnknownSheet(key))?;
    let block = match axis {
        Axis::Rows => RangeRef::rows(at, at.saturating_add(count - 1)),
        Axis::Cols => RangeRef::cols(at, at.saturating_add(count - 1)),
    };
    sheet.take_cells(block);
    match axis {
        Axis::Rows => sheet.cells.shift_rows(at.saturating_add(count), -i64::from(count)),
        Axis::Cols => sheet.cells.shift_cols(at.saturating_add(count), -i64::from(count)),
    }
    sheet.shift_features(axis.adjust(), at, count, false);
    rewrite_attached(wb, &name, &adjust::Edit::Delete { axis: axis.adjust(), at, count })
}

fn delete_sheet(wb: &mut Workbook, keys: &mut Vec<SheetKey>, key: SheetKey) -> Result<(), ApplyError> {
    if wb.protected_structure {
        return Err(ApplyError::ProtectedStructure);
    }
    let index = sheet_index(keys, key)?;
    let name = wb.sheet(index).ok_or(ApplyError::UnknownSheet(key))?.name.clone();
    let order: Vec<String> = wb.sheets.iter().map(|sheet| sheet.name.clone()).collect();
    let visible = wb.sheets.iter().filter(|sheet| sheet.visibility == Visibility::Visible).count();
    if visible <= 1 && wb.sheet(index).is_some_and(|sheet| sheet.visibility == Visibility::Visible) {
        return Err(ApplyError::LastSheet);
    }
    wb.sheets.remove(index);
    keys.remove(index);
    for si in 0..wb.sheets.len() {
        let formulas: Vec<(CellRef, Arc<Formula>)> = wb
            .sheet(si)
            .map(|sheet| sheet.cells.iter().filter_map(|(at, cell)| cell.formula.clone().map(|formula| (at, formula))).collect())
            .unwrap_or_default();
        let Some(sheet) = wb.sheet_mut(si) else { continue };
        for (at, formula) in formulas {
            let Some(expr) = formula.expr() else { continue };
            let adjusted = adjust::delete_sheet(expr, &name, &order);
            if gridcraft_formula::print(&adjusted) == formula.text {
                continue;
            }
            let mut next = Formula::from_expr(adjusted);
            next.array = formula.array;
            next.dynamic = formula.dynamic;
            if let Some(cell) = sheet.cells.get_mut(at) {
                cell.formula = Some(Arc::new(next));
            }
        }
    }
    // Chart series, a control's linked cell and a Python `xl("…")` literal that named the deleted
    // sheet become `#REF!`/`#BLOCKED!`, as they do through the app's own Delete Sheet.
    wb.rewrite_python_refs(&|_, expr| adjust::delete_sheet(expr, &name, &order)).map_err(|error| ApplyError::Unsupported(error.to_string()))?;
    wb.rewrite_cell_links(|_, expr| adjust::delete_sheet(expr, &name, &order));
    wb.names.retain(|defined| defined.scope != Some(index));
    for defined in wb.names.iter_mut() {
        if let Some(scope) = defined.scope.as_mut()
            && *scope > index
        {
            *scope -= 1;
        }
        if let Ok(expr) = gridcraft_formula::parse_name(&defined.formula) {
            defined.formula = gridcraft_formula::print(&adjust::delete_sheet(expr, &name, &order));
        }
    }
    if wb.active_sheet() >= wb.sheets.len() || wb.active_sheet() > index {
        wb.set_active_sheet(wb.active_sheet().saturating_sub(1).min(wb.sheets.len().saturating_sub(1)));
    }
    Ok(())
}

fn move_sheet(wb: &mut Workbook, keys: &mut Vec<SheetKey>, key: SheetKey, to: u32) -> Result<(), ApplyError> {
    if wb.protected_structure {
        return Err(ApplyError::ProtectedStructure);
    }
    let index = sheet_index(keys, key)?;
    let len = wb.sheets.len();
    if len == 0 {
        return Err(ApplyError::UnknownSheet(key));
    }
    let at = (to as usize).min(len - 1);
    if at == index {
        return Ok(());
    }
    let sheet = wb.sheets.remove(index);
    keys.remove(index);
    wb.sheets.insert(at, sheet);
    keys.insert(at, key);
    // Names scoped to a sheet follow it, as the app's Move Sheet does.
    for defined in wb.names.iter_mut() {
        if let Some(scope) = defined.scope.as_mut() {
            *scope = match *scope {
                x if x == index => at,
                x if index < x && x <= at => x - 1,
                x if at <= x && x < index => x + 1,
                x => x,
            };
        }
    }
    wb.set_active_sheet(at);
    Ok(())
}

/// Whether two structural images depict the same document. The recorded [`DocumentImage::version`]
/// is lineage metadata, not content: a step's `after` image still describes the document after
/// later cell sets moved the version on, so undo compares the workbook and the key order only.
fn same_image(current: &DocumentImage, recorded: &DocumentImage) -> bool {
    current.workbook == recorded.workbook && current.keys == recorded.keys
}

/// Copies the receiver's local read of the file — the runtime sheet identity, the `sheetId` and
/// the unmodelled parts kept for saving — into a structural image that cannot carry them (the
/// image is JSON and those fields are skipped). Matched by [`SheetKey`], so a sheet the image does
/// not have is simply not restored, and a sheet it has keeps the parts this replica read.
fn keep_local_provenance(restored: &mut Workbook, restored_keys: &[SheetKey], local: &Workbook, local_keys: &[SheetKey]) {
    for (index, key) in restored_keys.iter().enumerate() {
        let Some(local_sheet) = local_keys.iter().position(|known| known == key).and_then(|local_index| local.sheets.get(local_index)) else {
            continue;
        };
        let Some(shared) = restored.sheets.get_mut(index) else { continue };
        let sheet = Arc::make_mut(shared);
        sheet.uid = local_sheet.uid;
        sheet.file_id = local_sheet.file_id;
        sheet.preserved = local_sheet.preserved.clone();
    }
}

/// Refuses a line edit on a sheet whose kept file content draws form controls or embedded objects:
/// their positions live in a raw legacy VML drawing the model cannot move, and leaving it behind
/// would save them at the old coordinates.
fn check_kept_drawings(sheet: &Sheet) -> Result<(), ApplyError> {
    if sheet.preserved.as_ref().is_some_and(|kept| kept.has_anchored_drawings()) {
        return Err(ApplyError::Unsupported(
            "the sheet keeps form controls or embedded objects whose anchors live in raw file XML, and a line edit cannot move them".to_string(),
        ));
    }
    Ok(())
}

/// Rewrites the references a line edit moves: every formula, name, chart series, control link and
/// Python `xl("…")` literal through [`Workbook::rewrite_refs`], then the reference text attached to
/// the sheets (sparkline and PivotTable sources). A Python rewrite that would not fit one cell
/// refuses the whole set with [`ApplyError::Unsupported`]; `apply_ops` works on a copy, so the
/// document is left as it was.
fn rewrite_attached(wb: &mut Workbook, target: &str, edit: &adjust::Edit) -> Result<(), ApplyError> {
    wb.rewrite_refs(target, edit).map_err(|error| ApplyError::Unsupported(error.to_string()))?;
    for index in 0..wb.sheets.len() {
        let host = wb.sheets.get(index).map(|sheet| sheet.name.clone()).unwrap_or_default();
        if let Some(sheet) = wb.sheet_mut(index) {
            sheet.rewrite_attached_refs(&host, target, edit);
        }
    }
    Ok(())
}

/// Retargets a PivotChart's `Sheet!PivotTable` link when it names `old`. A link that names another
/// sheet, or carries an external `[Book.xlsx]` prefix, keeps its text.
fn retarget_pivot_link(link: &str, old: &str, new: &str) -> String {
    let Some((sheet, pivot)) = link.rsplit_once('!') else { return link.to_string() };
    let sheet = gridcraft_core::unquote_sheet(sheet.trim());
    if !sheet.eq_ignore_ascii_case(old) {
        return link.to_string();
    }
    format!("{}!{}", gridcraft_formula::quote_sheet(new), pivot.trim())
}
