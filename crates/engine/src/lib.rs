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
pub mod display;
pub mod file_access;
pub mod fill;
pub mod io;
pub mod links;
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

use std::collections::HashMap;
use std::sync::Arc;

use gridcraft_calc::Calc;
use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::Workbook;
use serde::Serialize;
use serde_json::Value as Json;

pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command, register_test_command};
pub use gridcraft_calc as calc;
pub use gridcraft_core as core;
pub use gridcraft_formula as formula;
pub use gridcraft_functions as functions;
pub use gridcraft_math as math;
pub use gridcraft_model as model;
pub use gridcraft_numfmt as numfmt;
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
    /// This step's identity, handed out in creation order across every document: a
    /// deferred paste record attaches only to a step created by the command or group
    /// that pasted, never to whatever step happens to be latest later.
    pub(crate) id: u64,
    /// The object cuts this step made, each with the clipboard sequence at the cut:
    /// undoing this step suspends a still-pending one (the originals are back),
    /// redoing it makes it pending again. Recovery follows this specific step, not
    /// the undo depth, so undoing a later edit leaves the cut pending and discarding
    /// the redo branch drops it for good. A step can hold several (a macro that cut,
    /// pasted and cut again); they apply in sequence order.
    pub(crate) object_cuts: Vec<(u64, u64, u64)>,
    /// The object cuts this step pasted: undoing this step makes a spent cut pending
    /// again (the destination objects are gone), redoing it spends it again. Only
    /// while no copy or transfer since the paste has replaced it (the clipboard
    /// sequence): a copy made since is the person's current copy and is not replaced.
    pub(crate) object_pastes: Vec<ObjectPaste>,
}

/// The next history-step identity (see [`HistoryEntry::id`]).
static NEXT_HISTORY_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The last history-step identity handed out.
fn history_id_now() -> u64 {
    NEXT_HISTORY_ID.load(std::sync::atomic::Ordering::Relaxed).saturating_sub(1)
}

impl HistoryEntry {
    /// A step with no object cut or paste tied to it.
    pub fn new(label: String, wb: Arc<Workbook>, selection: Selection, retained_bytes: usize) -> HistoryEntry {
        let id = NEXT_HISTORY_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        HistoryEntry { label, wb, selection, retained_bytes, id, object_cuts: Vec::new(), object_pastes: Vec::new() }
    }
}

/// A cut spent by a paste step, kept with the step so undoing the paste re-arms it.
#[derive(Clone, Debug)]
pub(crate) struct ObjectPaste {
    pub(crate) clip: ObjectClipboard,
    /// The objects the paste inserted, by their destination ids: closing the
    /// destination without saving discards them, and whether its saved
    /// workbook holds any of them tells a durable acceptance from one the
    /// discard takes back.
    pub(crate) inserted: Vec<model::ObjRef>,
    /// The clipboard sequence just after the paste spent the cut: an intervening
    /// copy or transfer moves the sequence on, so undoing this paste later does not
    /// re-arm its cut over (or as) a newer transfer's clipboard state. Undo and
    /// redo replaying the paste move it to the sequence they leave behind.
    pub(crate) seq: u64,
    /// The sequence at the paste itself, never rewritten: the order cut and paste
    /// events of a step apply in.
    pub(crate) ord: u64,
}

/// A cut a paste spent, waiting to be tied to the paste's undo step. It belongs to
/// the command frame and undo groups that were running when it pasted: a rollback of
/// one of those groups discards it with the insertion, and it attaches only to a
/// step that frame or group created.
#[derive(Clone, Debug)]
pub(crate) struct PendingPaste {
    pub(crate) doc: u64,
    pub(crate) clip: ObjectClipboard,
    /// The objects the paste inserted, as [`ObjectPaste::inserted`].
    pub(crate) inserted: Vec<model::ObjRef>,
    pub(crate) seq: u64,
    /// Undo groups open on `doc` when the paste ran.
    pub(crate) groups: Vec<u64>,
}

/// A cut paste a destination committed, kept at session level until the
/// transfer resolves: destination undo history is bounded, so closing the
/// destination without saving must still find every unsaved acceptance to
/// retract, however many edits followed it. Entries whose inserted objects
/// stand in neither the destination's current nor its saved workbook (the
/// paste was undone and that removal saved, or rolled back) are pruned.
#[derive(Clone, Debug)]
pub(crate) struct TransferPaste {
    pub(crate) doc: u64,
    pub(crate) clip: ObjectClipboard,
    pub(crate) inserted: Vec<model::ObjRef>,
    pub(crate) seq: u64,
    /// For a retained saved-destination claim: the destination file that
    /// holds the insertion, so reopening that file and saving the removal
    /// there releases the claim. `None` for a registry entry and for an
    /// exported-bytes claim, whose copy the session cannot follow.
    pub(crate) path: Option<String>,
    /// The inserted objects as the destination file held them when this
    /// claim was retained, so reopening that file can recognise the
    /// insertion even when import renumbered its objects (a form
    /// control, or a drawing object another application renumbered).
    /// Empty for a registry entry and an exported-bytes claim, which
    /// no file reopening releases.
    pub(crate) saved_inserted: Vec<CopiedObject>,
    /// The insertion was handed out as encoded workbook bytes the host
    /// acknowledged delivering (a browser download): that copy is durable
    /// outside the session, so the claim stands like a saved file's, and
    /// saving a removal in the live destination does not release it.
    pub(crate) exported: bool,
}

/// How a retained claim's insertion became durable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClaimKind {
    /// Saved in the destination's file, which has since closed.
    SavedFile,
    /// Handed out as acknowledged encoded bytes (a browser download).
    Exported,
}

/// A cut waiting to be tied to the undo step that removed its originals. Recorded
/// when the cut is made, independently of whether it is still the pending
/// clipboard when its command or group ends: a macro that cuts and pastes in one
/// group consumes the clipboard before the group closes, and the step must still
/// carry the cut event, or undoing it would restore the originals and re-arm the
/// paste beside them. A rollback of a group open when the cut was made discards
/// it with the removal; while such a group is still open the cut is not yet
/// transferable to another workbook (see `object.paste`).
#[derive(Clone, Debug)]
pub(crate) struct PendingCut {
    pub(crate) doc: u64,
    pub(crate) id: u64,
    pub(crate) seq: u64,
    /// Undo groups open on `doc` when the cut was made.
    pub(crate) groups: Vec<u64>,
}

/// The identities of what the session clipboard holds: the cell copy, the object copy
/// (with its paste count) and a suspended cut. A new copy gets a new identity, so a
/// change of contents is told from the same contents restored.
pub(crate) type ClipboardIds = (Option<u64>, Option<(u64, u32)>, Option<u64>, Vec<u64>);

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
    /// The clipboard (cells, objects and a suspended cut) as it was when the group began,
    /// with its identities and the group that last changed it: a rollback puts it back
    /// when the group itself changed it, so a cut made inside goes with its edits and a
    /// cut from before that the group spent is pending again, while a copy made
    /// independently in another workbook while the group was open is left alone.
    clipboard: Option<Clipboard>,
    object_clipboard: Option<ObjectClipboard>,
    undone_object_cut: Option<ObjectClipboard>,
    clipboard_ids: ClipboardIds,
    clipboard_owner: Option<(u64, u64)>,
    /// Recovered cuts queued behind the clipboard when the group began, and
    /// the explicit-clear sequence then: a rollback restores both with the
    /// clipboard, so a copy or clear inside the group does not discard a
    /// queued payload or block a recovery it never made.
    recovered_object_cuts: Vec<ObjectClipboard>,
    clipboard_cleared_seq: u64,
    /// The clipboard sequence when the group began: a rollback that restores this
    /// clipboard restores the sequence with it, so a paste made before the group
    /// still stands as it left the clipboard and undoing it re-arms its cut.
    clipboard_seq: u64,
    /// The last history-step identity when the group began: the group's own step is
    /// the first one created after it.
    history_id: u64,
}

/// One clipboard change while an undo group was open, with the state it left and
/// who made it (the innermost group on its document, or `None` for an independent
/// change). A group rollback restores the latest state an independent change
/// left, or the group's own starting state when there was none, sequence
/// included either way: the group's changes go, an independent copy made while
/// the group was open (a paused debugger, say) stays, and the sequence still
/// stands as the last surviving transfer left it. Kept only while a group is
/// open.
#[derive(Clone, Debug)]
pub(crate) struct ClipboardChange {
    pub(crate) seq: u64,
    pub(crate) owner: Option<(u64, u64)>,
    pub(crate) clipboard: Option<Clipboard>,
    pub(crate) object_clipboard: Option<ObjectClipboard>,
    pub(crate) undone_object_cut: Option<ObjectClipboard>,
    pub(crate) recovered_object_cuts: Vec<ObjectClipboard>,
    pub(crate) clipboard_cleared_seq: u64,
    pub(crate) ids: ClipboardIds,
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
    /// This copy's identity (see [`ClipboardIds`]).
    pub(crate) id: u64,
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

/// One floating object held by the object clipboard: a clone of the object as copied, so it can
/// be pasted after the original is moved or deleted, and into another sheet or workbook. A chart
/// also carries the original chart part kept for it, so a pasted copy saves with the same
/// unmodelled chart XML as the original would have.
#[derive(Clone, Debug)]
pub enum CopiedObject {
    Chart { chart: model::Chart, preserved: Option<model::PreservedChart> },
    Image(model::Image),
    Shape(model::Shape),
    Slicer(model::Slicer),
    Control(model::FormControl),
}

/// The object clipboard: floating objects copied or cut with `object.copy`, pasted with
/// `object.paste`. Separate from the cell [`Clipboard`]: copying cells replaces it and copying
/// objects replaces that, as the host clipboard holds one copy at a time.
#[derive(Clone, Debug)]
pub struct ObjectClipboard {
    /// This copy's identity (see [`ClipboardIds`]).
    pub(crate) id: u64,
    /// The document the objects were copied from.
    pub(crate) source_doc: u64,
    /// The macros the copied buttons run, as they were in the source workbook: pasting
    /// into another workbook installs them there (under a fresh name when that workbook
    /// has a different macro of the same name), so a button never silently runs whatever
    /// macro of that name the destination happens to hold.
    pub(crate) macros: Vec<model::Macro>,
    /// Names copied buttons run that the source workbook does not define:
    /// pasting into another workbook that defines one must not silently
    /// bind the button to that unrelated macro, so the pasted button is
    /// pointed at a fresh name no macro defines instead.
    pub(crate) missing_macros: Vec<String>,
    pub(crate) objects: Vec<CopiedObject>,
    /// A cut pastes once, as in Excel; a copy pastes as often as asked.
    pub(crate) cut: bool,
    /// Pastes so far: each paste lands one step further from where the objects were copied.
    pub(crate) pastes: u32,
    /// Trust of the source document, as the cell clipboard carries: pasting a form button
    /// whose action came from a file leaves the destination untrusted, so pressing it asks
    /// first just as it would have in the source.
    pub(crate) trust: Trust,
    /// For a cut: the document it was cut from and the cut's identity, which the undo step
    /// that removed the originals also carries ([`HistoryEntry::object_cuts`]). Undoing that
    /// step restores the originals, so the pending cut is cancelled rather than pasting
    /// duplicates of them; redoing it brings the cut back.
    pub(crate) cut_from: Option<(u64, u64)>,
}

impl Default for ObjectClipboard {
    fn default() -> Self {
        ObjectClipboard {
            id: 0,
            source_doc: 0,
            macros: Vec::new(),
            missing_macros: Vec::new(),
            objects: Vec::new(),
            cut: false,
            pastes: 0,
            trust: Trust::Local,
            cut_from: None,
        }
    }
}

impl ObjectClipboard {
    /// Whether this copy is a cut, which pastes once and is then spent.
    pub fn is_cut(&self) -> bool {
        self.cut
    }

    /// This copy's identity: a front end binds what it published for a copy (the
    /// object names on the host clipboard) to this, so a marker left by one transfer
    /// is never taken for another's.
    pub fn copy_id(&self) -> u64 {
        self.id
    }
}

impl Clipboard {
    /// Where the copied sheet sits in `wb` now. `sheet` is its index when copied, and moving,
    /// inserting or deleting tabs changes that, so a paste into the source workbook finds the
    /// sheet by identity (#3867). `None` when the sheet is gone. Callers must pass the source
    /// document's workbook (check `doc_uid` first): sheets are matched by uid alone, which a
    /// clone of a workbook keeps, so this does not tell one workbook from another.
    pub fn live_sheet(&self, wb: &Workbook) -> Option<usize> {
        let uid = self.wb.sheet(self.sheet)?.uid.get();
        wb.sheets.iter().position(|sh| sh.uid.get() == uid)
    }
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
    let comment_text_bytes = |author: &str, text: &str, replies: &Vec<(String, String)>, dates: &Vec<String>| {
        // The vectors' own storage counts too: an empty reply still takes an element.
        let replies = replies.iter().fold(replies.capacity().saturating_mul(std::mem::size_of::<(String, String)>()), |n, (a, t)| {
            n.saturating_add(a.len()).saturating_add(t.len())
        });
        let dates = dates.iter().fold(dates.capacity().saturating_mul(std::mem::size_of::<String>()), |n, d| n.saturating_add(d.len()));
        author.len().saturating_add(text.len()).saturating_add(replies).saturating_add(dates)
    };
    let comments = sheet.comments.values().fold(0usize, |sum, c| {
        let primary = comment_text_bytes(&c.author, &c.text, &c.replies, &c.dates);
        let other_storage = c.other_threads.capacity().saturating_mul(std::mem::size_of::<gridcraft_model::CommentThread>());
        let others = c
            .other_threads
            .iter()
            .fold(other_storage, |n, thread| n.saturating_add(comment_text_bytes(&thread.author, &thread.text, &thread.replies, &thread.dates)));
        sum.saturating_add(std::mem::size_of::<gridcraft_model::Comment>()).saturating_add(primary).saturating_add(others)
    });
    sheet.hyperlinks.values().fold(comments, |sum, h| {
        sum.saturating_add(std::mem::size_of::<gridcraft_model::Hyperlink>() + h.target.len() + h.tooltip.as_ref().map_or(0, String::len))
    })
}

fn history_retained_bytes(older: &Workbook, newer: &Workbook) -> usize {
    let mut bytes = std::mem::size_of::<Workbook>();
    let mut old_notes = HashMap::new();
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
        old_notes.extend(
            sheet.comments.values().filter_map(|comment| comment.preserved_note_text.as_deref()).map(|note| (std::ptr::from_ref(note), note)),
        );
    }
    // A copied or moved note can share the same formatted text, even on a different sheet.
    for sheet in &newer.sheets {
        if old_notes.is_empty() {
            break;
        }
        for note in sheet.comments.values().filter_map(|comment| comment.preserved_note_text.as_deref()) {
            old_notes.remove(&std::ptr::from_ref(note));
        }
    }
    for note in old_notes.into_values() {
        bytes = bytes
            .saturating_add(std::mem::size_of_val(note))
            .saturating_add(note.author.capacity())
            .saturating_add(note.text.capacity())
            .saturating_add(note.xml.capacity());
    }
    // Snapshots share the macro list until a change to it; a snapshot with its own list keeps it.
    if !older.macros.shares(&newer.macros) {
        bytes = bytes.saturating_add(older.macros.estimated_bytes());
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
    history.push(HistoryEntry::new(label, wb, selection, retained_bytes));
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
            scripts_trusted,
            trust,
            touched: None,
            edits: None,
            go_to_recent: vec![],
            distinct_disclosed: vec![],
        }
    }
    /// Report whether the current workbook differs from the last saved snapshot.
    pub fn is_dirty(&self) -> bool {
        !Arc::ptr_eq(&self.wb, &self.saved)
    }
    /// Reinterprets formula date text in the session's region, preserving the saved state.
    /// Undo/redo uses this too: a history snapshot must not restore an old application option.
    pub(crate) fn apply_region(&mut self, region: &'static gridcraft_core::Region) {
        if *self.wb.region == *region {
            return;
        }
        let dirty = self.is_dirty();
        let before = self.wb.clone();
        let mut wb = (*self.wb).clone();
        wb.region = region;
        self.calc.recalc_all(&mut wb);
        self.wb = Arc::new(wb);
        if !dirty {
            self.saved = self.wb.clone();
        }
        for entry in self.undo.iter_mut().chain(&mut self.redo) {
            if Arc::ptr_eq(&entry.wb, &before) {
                entry.wb = self.wb.clone();
            }
        }
        self.revision += 1;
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
    /// Object ids for new objects in this workbook: free in the current
    /// workbook, not used by the saved one, and not in `reserved`. An id
    /// the saved workbook still holds for an object deleted since would
    /// alias that older object, and a cut transfer's durability checks
    /// read the saved workbook by id: reusing it would mark an unsaved
    /// paste saved. A reserved id is one a transfer record still cites
    /// for this workbook (see [`Session::free_object_ids`]).
    pub(crate) fn free_object_ids(&self, count: usize, reserved: &std::collections::HashSet<u32>) -> Vec<u32> {
        let saved: std::collections::HashSet<u32> = self
            .saved
            .sheets
            .iter()
            .flat_map(|sh| {
                sh.charts
                    .iter()
                    .map(|o| o.id)
                    .chain(sh.images.iter().map(|o| o.id))
                    .chain(sh.shapes.iter().map(|o| o.id))
                    .chain(sh.tables.iter().map(|o| o.id))
                    .chain(sh.slicers.iter().map(|o| o.id))
                    .chain(sh.controls.iter().map(|o| o.id))
            })
            .collect();
        self.wb
            .free_object_ids(count.saturating_add(saved.len()).saturating_add(reserved.len()))
            .into_iter()
            .filter(|id| !saved.contains(id) && !reserved.contains(id))
            .take(count)
            .collect()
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
    #[serde(deserialize_with = "deserialize_default_col_width")]
    pub default_column_width: f32,
    /// Zoom percentage for sheets in a newly created blank workbook.
    /// This application preference is not applied to workbooks opened from files.
    pub default_zoom: u16,
    /// ISO currency code used by Home > Accounting when no symbol is given.
    #[serde(deserialize_with = "lenient_accounting_currency")]
    pub default_accounting_currency: String,
    /// "auto", "before" or "after" the number.
    #[serde(deserialize_with = "lenient_accounting_position")]
    pub accounting_symbol_position: String,
    pub sheets_in_new_workbook: usize,
    pub r1c1: bool,
    /// Words added with Add to Dictionary.
    pub user_dictionary: Vec<String>,
    /// View › Show › Formula Bar (an application option in Excel, not saved in the file).
    pub formula_bar: bool,
    /// The formatting and date-text region, independent of interface language. `auto` uses the
    /// host default, or en-US in headless mode. This runtime option is not saved in XLSX.
    /// Stored as `numberRegion`: builds before System existed wrote `region: "en-US"` for everyone,
    /// which would otherwise pin those users to en-US.
    #[serde(rename = "numberRegion")]
    pub region: String,
    /// The statistics the status bar shows for a selection (right-click the status bar).
    pub status_bar: StatusBarStats,
    /// Formulas › Recently Used: the functions most recently entered in a formula, newest first
    /// (at most [`recent::MAX`]; see [`recent`]). An application list, as in Excel.
    #[serde(deserialize_with = "recent::lenient")]
    pub recent_functions: Vec<String>,
}

/// Reads a saved string leniently: one of `allowed`, else `default` (a value of another type
/// included), so a hand-edited or damaged `prefs.json` loses this setting, never the other
/// preferences.
fn lenient_choice<'de, D: serde::Deserializer<'de>>(d: D, allowed: &[&str], default: &str) -> std::result::Result<String, D::Error> {
    let raw = <Json as serde::Deserialize>::deserialize(d)?;
    Ok(raw.as_str().filter(|v| allowed.contains(v)).unwrap_or(default).to_string())
}

fn lenient_accounting_currency<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    lenient_choice(d, &["USD", "EUR", "GBP", "CHF"], "USD")
}

fn lenient_accounting_position<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    lenient_choice(d, &["auto", "before", "after"], "auto")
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
    /// Start sessions with canonical interface options and the default en-US formula region.
    fn default() -> Self {
        Prefs {
            enter_direction: "down".into(),
            autocomplete: true,
            user_name: "GridCraft User".into(),
            default_font: gridcraft_model::DEFAULT_FONT.into(),
            default_font_size: gridcraft_model::DEFAULT_FONT_SIZE,
            default_column_width: gridcraft_model::DEFAULT_COL_WIDTH,
            default_zoom: 100,
            default_accounting_currency: "USD".into(),
            accounting_symbol_position: "auto".into(),
            sheets_in_new_workbook: 1,
            r1c1: false,
            user_dictionary: vec![],
            formula_bar: true,
            region: "auto".into(),
            status_bar: StatusBarStats::default(),
            recent_functions: recent::defaults(),
        }
    }
}

impl Prefs {
    /// The width applied when a blank workbook is created, in 96-dpi pixels.
    /// Invalid values from hand-edited preferences fall back to the default.
    pub fn new_workbook_column_width(&self) -> f32 {
        let width = self.default_column_width;
        if width.is_finite() && (0.0..=1800.0).contains(&width) { width } else { gridcraft_model::DEFAULT_COL_WIDTH }
    }
}

/// Deserializes `defaultColumnWidth` leniently so an invalid hand-edited preference falls back to
/// [`gridcraft_model::DEFAULT_COL_WIDTH`] without discarding sibling settings. Malformed JSON
/// syntax errors, and numbers outside the `f64` range (such as `1e400`) that `serde_json` refuses
/// while parsing, still fail the whole preferences parse.
fn deserialize_default_col_width<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<f32, D::Error> {
    use serde::Deserialize;
    let val = serde_json::Value::deserialize(d)?;
    Ok(val
        .as_f64()
        .filter(|w| w.is_finite() && (0.0..=1800.0).contains(w))
        .map(|w| if w == 0.0 { 0.0 } else { w as f32 })
        .unwrap_or(gridcraft_model::DEFAULT_COL_WIDTH))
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
    /// Floating objects copied or cut with `object.copy`, for `object.paste`.
    pub object_clipboard: Option<ObjectClipboard>,
    /// A cut object copy whose cut was undone: redoing the cut restores it as the pending
    /// cut. Replaced by the next copy of cells or objects.
    pub(crate) undone_object_cut: Option<ObjectClipboard>,
    /// Cut payloads closing an unsaved destination returned while the one
    /// clipboard was already holding another returned cut: several unsaved
    /// moves into one discarded workbook each recover, one paste at a time,
    /// instead of only the most recent. A new copy or an explicit clear
    /// discards the queue, as it replaces the clipboard it waits behind.
    pub(crate) recovered_object_cuts: Vec<ObjectClipboard>,
    /// Cut pastes destinations committed (see [`TransferPaste`]).
    pub(crate) transfer_pastes: Vec<TransferPaste>,
    /// Saved-destination claims whose destination has closed: the
    /// destination's file holds the insertion, so the source must not
    /// save or close with the originals back in its file, even though
    /// the destination is no longer open to consult. Kept while the
    /// source is open (its undo history could still restore the
    /// originals); dropped when the source closes with the deletion
    /// standing in its saved file.
    pub(crate) saved_destination_claims: Vec<TransferPaste>,
    /// Exported-bytes claims encoded but not yet acknowledged as
    /// delivered, by the token `file.saveBytes` handed the host: the
    /// browser save picker may still be open, and cancelling it must
    /// leave no claim, while completing it claims exactly the
    /// insertion the encoded bytes held. Until the host answers, the
    /// pending claim guards like a delivered one, so the cut cannot
    /// be redirected beside a copy that may still land; discarding
    /// the destination still returns the payload, as nothing is
    /// durable yet.
    pub(crate) pending_exported_claims: Vec<(u64, Vec<TransferPaste>)>,
    /// Last download-acknowledgment token handed out.
    next_acknowledgment: u64,
    /// Cut identities whose source workbook has closed with the deletion
    /// standing in its saved file: a destination claim retained after that
    /// close guards nothing (no file holds the originals, and the source
    /// cannot save or close again), so it is skipped or dropped instead of
    /// retaining the payload for the session. Kept while a transfer
    /// record, claim or clipboard still references the cut.
    pub(crate) closed_source_cuts: std::collections::HashSet<u64>,
    /// The clipboard sequence an explicit clear or replacement left behind
    /// (`edit.clearClipboard`, the host clipboard moving on): close recovery
    /// must not resurrect a cut the person cleared after its paste, however
    /// empty the clipboard stands when the destination closes.
    pub(crate) clipboard_cleared_seq: u64,
    pub prefs: Prefs,
    /// Per-launch selection; serialized preferences retain the user's deliberate choice.
    region_override: Option<&'static gridcraft_core::Region>,
    /// A native host's effective settings. Headless sessions leave this unset.
    system_region: Option<&'static gridcraft_core::Region>,
    /// Running commands' content snapshots, rebound when only their runtime region changes.
    /// One entry per active execute call; released as that call returns, including on panic.
    region_frames: Vec<Option<(u64, Arc<Workbook>)>>,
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
    /// The recording buffer while a recorder runs ([`Session::start_recording`]): top-level
    /// commands with the place they ran in, kept apart from the journal.
    pub recorder: Option<record::Recorder>,
    /// How many `execute` calls are running (0 between top-level commands).
    depth: u32,
    /// How many journaled commands are running, plus one while Run Script runs its steps (it
    /// raises the count itself, as it is not a journaled command). Only the outermost one is
    /// journaled; Run Script stores its steps together so replay preserves its single undo boundary.
    journal_nesting: u32,
    /// The steps the last successful `automate.runScript` or `macro.run` ran while a recorder was
    /// on, for the recorder to keep with that step (see [`record::Recorder::ran`]); taken by the
    /// recording hook.
    pub(crate) script_ran: Option<Vec<(String, Json)>>,
    /// Macros the person allowed to run in this session: (document uid, the macro's content as
    /// canonical JSON, from [`macros::fingerprint`]).
    pub macro_approvals: std::collections::HashSet<(u64, String)>,
    /// The macro being debugged, between debugger actions.
    pub macro_debug: Option<macros::debug::Debugger>,
    /// How many times `view.defaultZoom` was given a percent. Like the preference it counts, a
    /// macro run or dry run that is rolled back puts it back, so a debugger can tell whether a
    /// kept top-level command chose the zoom, at any depth, even to the value it already had.
    pub(crate) default_zoom_writes: u64,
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
    /// Last object-cut identity handed out (see [`HistoryEntry::object_cuts`]).
    next_object_cut: u64,
    /// Last clipboard-copy identity handed out (see [`ClipboardIds`]).
    next_clipboard_id: u64,
    /// The group (its id and document) that last changed the clipboard, for
    /// [`Session::group_rollback`]: `None` when the last change was independent of any
    /// group, so a rollback leaves it alone.
    clipboard_owner: Option<(u64, u64)>,
    /// The clipboard identities as last noted, to tell a change from a restore.
    clipboard_seen: ClipboardIds,
    /// Cuts pastes just spent, waiting to be tied to their undo steps by
    /// [`Session::sync_object_cut`].
    pub(crate) pending_paste_cuts: Vec<PendingPaste>,
    /// Cuts made, waiting to be tied to their undo steps by
    /// [`Session::sync_object_cut`] (see [`PendingCut`]).
    pub(crate) pending_cut_records: Vec<PendingCut>,
    /// Clipboard changes since the oldest open group began (see
    /// [`ClipboardChange`]); empty while no group is open.
    pub(crate) clipboard_log: Vec<ClipboardChange>,
    /// Moves on at every copy, cut, object paste and clipboard replacement, so a
    /// paste step can tell whether the clipboard still stands as it left it even
    /// when both states are "empty" (two transfers in a row).
    pub(crate) clipboard_seq: u64,
    /// Object cuts (by cut identity) a committed paste spent, or whose originals an
    /// undo restored, while another document's redo step could still recreate them:
    /// redoing that step is refused until the spending paste is undone or the cut is
    /// redone, so one transfer never lands in two destinations. Kept only while a
    /// redo step references the cut.
    pub(crate) spent_object_cuts: std::collections::HashSet<u64>,
    /// Object cuts a destination currently holds through a committed paste.
    /// Redoing the source cut step must not clear such a cut's spent mark: the
    /// destination's objects are still there, so redoing an earlier paste of the
    /// same cut elsewhere would recreate it beside them. Undoing the committed
    /// paste removes the cut here (and its spent mark).
    pub(crate) committed_object_cuts: std::collections::HashSet<u64>,
    /// Object cuts whose originals an undo (or a group rollback) restored while
    /// the deletion has not been reapplied. A destination undoing its paste, or
    /// a group rollback restoring a logged clipboard, must not make such a cut
    /// pasteable again beside the restored originals, however the two
    /// workbooks' histories interleave. Redoing the cut removes it; entries no
    /// clipboard, log, group or history step references any more are pruned.
    pub(crate) restored_object_cuts: std::collections::HashSet<u64>,
    /// The last history-step identity when the outermost command began, so a
    /// deferred paste attaches only to a step that command created.
    frame_history_id: u64,
    /// The document whose workbook-authored action is running — a macro step or a
    /// command button's command — while it runs: it may paste only objects copied
    /// from its own workbook, never import the session clipboard's current
    /// contents from another one. Approving the macro or button never authorised
    /// whatever happens to be copied on a later run or press.
    pub(crate) authored_doc: Option<u64>,
    /// The group that last ended, so a command that opened and closed it can own the
    /// clipboard change it made inside.
    last_ended_group: Option<(u64, u64)>,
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
}

/// The region a tag names (`pt-BR`, case and `_` insensitive); an error listing the valid tags
/// when there is none.
pub fn find_region(tag: &str) -> Result<&'static gridcraft_core::Region> {
    gridcraft_core::region::find(tag).ok_or_else(|| {
        let tags: Vec<&str> = gridcraft_core::region::all().iter().map(|r| r.tag).collect();
        EngineError::Other(format!("unknown region {tag:?} (use one of {})", tags.join(", ")))
    })
}

/// The original objects a cut payload was copied from, by their source ids.
fn clip_originals(clip: &ObjectClipboard) -> Vec<model::ObjRef> {
    clip.objects
        .iter()
        .map(|o| match o {
            CopiedObject::Chart { chart, .. } => model::ObjRef::new(model::ObjKind::Chart, chart.id),
            CopiedObject::Image(image) => model::ObjRef::new(model::ObjKind::Image, image.id),
            CopiedObject::Shape(shape) => {
                model::ObjRef::new(if shape.kind == model::ShapeKind::Equation { model::ObjKind::Equation } else { model::ObjKind::Shape }, shape.id)
            }
            CopiedObject::Slicer(slicer) => model::ObjRef::new(model::ObjKind::Slicer, slicer.id),
            CopiedObject::Control(control) => model::ObjRef::new(model::ObjKind::Control, control.id),
        })
        .collect()
}

impl Session {
    /// Create an empty session with canonical defaults and no launch override.
    pub fn new() -> Session {
        Session::default()
    }
    /// Effective region: a launch override, an explicit preference, then system or canonical defaults.
    pub fn region(&self) -> &'static gridcraft_core::Region {
        self.region_override
            .or_else(|| gridcraft_core::region::find(&self.prefs.region))
            .or(self.system_region)
            .unwrap_or_else(gridcraft_core::region::default_region)
    }

    /// The active choice for the regional-format picker, including a one-launch override.
    pub fn region_choice(&self) -> &str {
        self.region_override.map_or(self.prefs.region.as_str(), |region| region.tag)
    }

    /// Supplies a host formatting default without persisting it in preferences or workbook files.
    pub fn set_system_region(&mut self, region: &'static gridcraft_core::Region) {
        self.system_region = Some(region);
        self.apply_region();
    }

    /// Whether an interactive editor uses the region's numeric marks, not the formula dialect.
    pub fn regional_number_entry(&self) -> bool {
        self.system_region.is_some() || self.region_override.is_some() || self.prefs.region != "auto"
    }
    /// Sets the region (a tag such as `pt-BR`) and recalculates every open document.
    /// This leaves source formulas, workbook dirty state and PivotTable reports unchanged;
    /// refresh PivotTables separately after changing their calculated source dates.
    pub fn set_region(&mut self, tag: &str) -> Result<&'static gridcraft_core::Region> {
        let setting = if tag.eq_ignore_ascii_case("auto") { "auto" } else { find_region(tag)?.tag };
        self.region_override = None;
        self.prefs.region = setting.into();
        self.apply_region();
        Ok(self.region())
    }
    /// Selects a per-launch region without changing serialized preferences.
    /// A later deliberate [`Session::set_region`] choice replaces this override and is persisted.
    pub fn set_region_override(&mut self, region: &'static gridcraft_core::Region) {
        self.region_override = Some(region);
        self.apply_region();
    }
    /// Applies the effective region to every open document after startup or preference changes.
    /// DATEVALUE and TIMEVALUE recalculate; input commands remain canonical en-US.
    pub fn apply_region(&mut self) {
        let region = self.region();
        for doc in &mut self.docs {
            let before = doc.wb.clone();
            doc.apply_region(region);
            Self::rebind_region_snapshots(&mut self.groups, &mut self.group_step, &mut self.region_frames, doc.uid, &before, &doc.wb);
        }
    }
    /// Retains group and running-command snapshot identity when only the runtime region changes.
    /// Matching aliases move together, so a clean group stays clean and a region-only change
    /// does not manufacture an undo step. Saved content and unrelated history are untouched.
    fn rebind_region_snapshots(
        groups: &mut [OpenGroup],
        step: &mut Option<GroupStep>,
        frames: &mut [Option<(u64, Arc<Workbook>)>],
        uid: u64,
        before: &Arc<Workbook>,
        after: &Arc<Workbook>,
    ) {
        if Arc::ptr_eq(before, after) {
            return;
        }
        for (doc, snapshot) in frames.iter_mut().flatten() {
            if *doc == uid && Arc::ptr_eq(snapshot, before) {
                *snapshot = after.clone();
            }
        }
        for group in groups.iter_mut().filter(|g| g.doc == uid) {
            if Arc::ptr_eq(&group.wb, before) {
                group.wb = after.clone();
            }
            for entry in &mut group.redo {
                if Arc::ptr_eq(&entry.wb, before) {
                    entry.wb = after.clone();
                }
            }
        }
        if let Some(step) = step.as_mut().filter(|s| s.doc == uid && Arc::ptr_eq(&s.after, before)) {
            step.after = after.clone();
        }
    }
    /// Rebind only aliases of the command's pre-region workbook in its rollback snapshots.
    /// Snapshots of different content retain their identity and undo/redo save points.
    fn rebind_command_snapshots(
        history: &mut Option<(Vec<HistoryEntry>, Vec<HistoryEntry>)>,
        groups: &mut [(u64, String, Arc<Workbook>, Selection)],
        before: &Arc<Workbook>,
        after: &Arc<Workbook>,
    ) {
        if let Some((undo, redo)) = history {
            for entry in undo.iter_mut().chain(redo) {
                if Arc::ptr_eq(&entry.wb, before) {
                    entry.wb = after.clone();
                }
            }
        }
        for (_, _, snapshot, _) in groups {
            if Arc::ptr_eq(snapshot, before) {
                *snapshot = after.clone();
            }
        }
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
    /// Opens a workbook in a new window, which becomes the active one, using the session region.
    pub fn add_document(&mut self, mut d: DocState) -> usize {
        d.apply_region(self.region());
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
            self.retract_discarded_transfers(&d);
            self.groups.retain(|g| g.doc != d.uid);
            // A macro being debugged in this workbook ends with it; its group just went.
            if self.macro_debug.as_ref().is_some_and(|m| m.doc == d.uid)
                && let Some(dbg) = self.macro_debug.take()
            {
                self.prefs.default_zoom = dbg.rollback_default_zoom();
            }
            self.windows.retain(|w| w.doc_uid != d.uid);
            if self.active_window.is_some_and(|w| self.window(w).is_none()) {
                self.activate_recent();
            } else if let Some(di) = self.active_window.and_then(|w| self.window(w)).and_then(|w| self.document_index(w.doc_uid)) {
                self.active = di;
            }
        }
    }
    /// The inserted objects as `wb` holds them, for a retained claim's
    /// recognition after a reopen (see [`TransferPaste::saved_inserted`]).
    /// An object `wb` no longer holds falls back to the payload's clone
    /// of it, so the claim still has something to recognise.
    fn capture_inserted(wb: &Workbook, clip: &ObjectClipboard, inserted: &[model::ObjRef]) -> Vec<CopiedObject> {
        inserted
            .iter()
            .enumerate()
            .filter_map(|(i, o)| {
                let found = wb.sheets.iter().find_map(|sh| match o.kind {
                    model::ObjKind::Chart => {
                        sh.charts.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Chart { chart: c.clone(), preserved: None })
                    }
                    model::ObjKind::Image => sh.images.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Image(c.clone())),
                    model::ObjKind::Shape | model::ObjKind::Equation => {
                        sh.shapes.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Shape(c.clone()))
                    }
                    model::ObjKind::Slicer => sh.slicers.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Slicer(c.clone())),
                    model::ObjKind::Control => sh.controls.iter().find(|c| c.id == o.id).map(|c| CopiedObject::Control(c.clone())),
                });
                found.or_else(|| clip.objects.get(i).cloned())
            })
            .collect()
    }
    /// The objects in `wb` that could be the retained insertion `saved`,
    /// by content rather than id: import may renumber an object (a form
    /// control always, a drawing object another application saved), and
    /// an identical twin is indistinguishable from the insertion, so
    /// every match counts and the claim stands while any remains.
    fn inserted_candidates(saved: &CopiedObject, wb: &Workbook) -> Vec<model::ObjRef> {
        let mut refs = Vec::new();
        for sh in &wb.sheets {
            match saved {
                CopiedObject::Chart { chart, .. } => refs.extend(
                    sh.charts
                        .iter()
                        .filter(|c| {
                            c.kind == chart.kind && c.title == chart.title && c.series.len() == chart.series.len() && c.source == chart.source
                        })
                        .map(|c| model::ObjRef::new(model::ObjKind::Chart, c.id)),
                ),
                CopiedObject::Image(image) => refs.extend(
                    sh.images
                        .iter()
                        .filter(|c| c.data == image.data && c.mime == image.mime && c.alt == image.alt)
                        .map(|c| model::ObjRef::new(model::ObjKind::Image, c.id)),
                ),
                CopiedObject::Shape(shape) => refs.extend(
                    sh.shapes
                        .iter()
                        .filter(|c| {
                            c.kind == shape.kind
                                && c.text == shape.text
                                && c.fill == shape.fill
                                && c.line == shape.line
                                && (c.rotation - shape.rotation).abs() < 0.01
                        })
                        .map(|c| {
                            model::ObjRef::new(
                                if c.kind == model::ShapeKind::Equation { model::ObjKind::Equation } else { model::ObjKind::Shape },
                                c.id,
                            )
                        }),
                ),
                CopiedObject::Slicer(slicer) => refs.extend(
                    sh.slicers
                        .iter()
                        .filter(|c| {
                            c.table == slicer.table
                                && c.column == slicer.column
                                && c.caption == slicer.caption
                                && c.selected == slicer.selected
                                && c.columns == slicer.columns
                        })
                        .map(|c| model::ObjRef::new(model::ObjKind::Slicer, c.id)),
                ),
                CopiedObject::Control(control) => refs.extend(
                    sh.controls
                        .iter()
                        .filter(|c| {
                            c.kind == control.kind
                                && c.text == control.text
                                && c.link == control.link
                                && c.action == control.action
                                && c.min == control.min
                                && c.max == control.max
                                && c.step == control.step
                                && c.page == control.page
                                && c.horizontal == control.horizontal
                                && c.print == control.print
                                && c.locked == control.locked
                        })
                        .map(|c| model::ObjRef::new(model::ObjKind::Control, c.id)),
                ),
            }
        }
        refs
    }
    /// Whether two paths name one file, whatever their spelling
    /// (`./book.xlsx`, a symlink).
    fn same_file_path(a: &str, b: &str) -> bool {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => a == b,
        }
    }
    /// Retains a saved destination's claim as it closes (see
    /// [`Session::saved_destination_claims`]): a same-workbook transfer
    /// leaves nothing in two files, and a claim already retained for
    /// this destination file, cut and insertion is not duplicated.
    fn retain_saved_destination_claim(&mut self, d: &DocState, clip: &ObjectClipboard, inserted: &[model::ObjRef], seq: u64) {
        let same_workbook = clip.cut_from.is_some_and(|(source, _)| source == d.uid);
        // The source already closed with its deletion saved: the move is
        // complete in the two files, nothing remains to guard, and
        // retaining the payload would keep it for the session. An
        // exported-bytes claim for the same transfer goes too, now that
        // the destination has closed as well and its payload can no
        // longer be re-armed by undoing the paste there.
        if clip.cut_from.is_some_and(|(_, cut_id)| self.closed_source_cuts.contains(&cut_id)) {
            self.saved_destination_claims.retain(|c| c.clip.cut_from != clip.cut_from || c.inserted != inserted);
            return;
        }
        if same_workbook {
            // The saved file itself holds the insertion and the
            // originals are in no other file: an exported claim for
            // the same transfer guards nothing once this workbook
            // closes with the insertion saved.
            self.saved_destination_claims.retain(|c| !(c.exported && c.clip.cut_from == clip.cut_from && c.inserted == inserted));
            return;
        }
        let retained = self
            .saved_destination_claims
            .iter()
            .any(|c| c.doc == d.uid && c.clip.cut_from == clip.cut_from && c.inserted == inserted && !c.exported && c.path == d.path);
        if !retained {
            self.saved_destination_claims.push(TransferPaste {
                doc: d.uid,
                clip: clip.clone(),
                inserted: inserted.to_vec(),
                seq,
                path: d.path.clone(),
                saved_inserted: Self::capture_inserted(&d.saved, clip, inserted),
                exported: false,
            });
        }
    }
    /// Retains a claim for the file a Save As is leaving: its saved
    /// state holds a cut insertion, and replacing the workbook's file
    /// and saved snapshot must not release the move while that first
    /// file still holds the copy. Saving the removal to the new file
    /// then cannot redirect the cut beside the old one; deleting the
    /// copy in the old file and saving there releases it, as for a
    /// destination that closed. A same-workbook transfer counts too:
    /// the old file is a second durable copy once the cut is
    /// redirected out of the workbook.
    pub(crate) fn retain_previous_file_claims(&mut self, uid: u64, old_path: &str, old_saved: &Workbook) {
        let holds = |refs: &[model::ObjRef]| refs.iter().any(|o| old_saved.sheets.iter().any(|sh| sh.has_object(*o)));
        for (doc, clip, inserted, _) in self.transfer_records() {
            if doc != uid || clip.cut_from.is_none() || !holds(&inserted) {
                continue;
            }
            let retained = self.saved_destination_claims.iter().any(|c| {
                c.doc == doc && c.clip.cut_from == clip.cut_from && c.inserted == inserted && !c.exported && c.path.as_deref() == Some(old_path)
            });
            if !retained {
                let seq = self.clipboard_seq;
                let saved_inserted = Self::capture_inserted(old_saved, &clip, &inserted);
                self.saved_destination_claims.push(TransferPaste {
                    doc,
                    clip,
                    inserted,
                    seq,
                    path: Some(old_path.to_string()),
                    saved_inserted,
                    exported: false,
                });
            }
        }
    }
    /// The exported-bytes claims encoding `uid`'s workbook would
    /// record: every cut insertion the workbook currently holds is
    /// durable in those bytes, although the live workbook's saved
    /// snapshot never moved, so it claims the transfer like a saved
    /// destination would. A same-workbook cut counts: the downloaded
    /// copy holds the insertion, and undoing the paste and
    /// redirecting the cut, or restoring and saving the originals,
    /// would leave it in two durable copies. Undoing the paste and
    /// redirecting the cut, or restoring and saving the originals, is
    /// then refused beside the downloaded copy.
    fn exported_claim_snapshot(&self, uid: u64) -> Vec<TransferPaste> {
        let holds = |wb: &Workbook, refs: &[model::ObjRef]| refs.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o)));
        let mut claims = Vec::new();
        for (doc, clip, inserted, _) in self.transfer_records() {
            if doc != uid || clip.cut_from.is_none() {
                continue;
            }
            if !self.docs.iter().find(|d| d.uid == doc).is_some_and(|d| holds(&d.wb, &inserted)) {
                continue;
            }
            let retained = self
                .saved_destination_claims
                .iter()
                .chain(claims.iter())
                .any(|c| c.doc == doc && c.clip.cut_from == clip.cut_from && c.inserted == inserted && c.exported);
            if !retained {
                claims.push(TransferPaste { doc, clip, inserted, seq: self.clipboard_seq, path: None, saved_inserted: Vec::new(), exported: true });
            }
        }
        claims
    }
    /// Commits exported-bytes claims whose delivery the host has
    /// confirmed. A claim both of whose workbooks have since closed,
    /// with no payload left to redirect, guards nothing and is not
    /// retained for the session.
    fn commit_exported_claims(&mut self, claims: Vec<TransferPaste>) {
        for claim in claims {
            let retained = self
                .saved_destination_claims
                .iter()
                .any(|c| c.doc == claim.doc && c.clip.cut_from == claim.clip.cut_from && c.inserted == claim.inserted && c.exported);
            let resolved = claim.clip.cut_from.is_some_and(|(_, cut_id)| {
                self.closed_source_cuts.contains(&cut_id)
                    && !self.docs.iter().any(|d| d.uid == claim.doc)
                    && [self.object_clipboard.as_ref(), self.undone_object_cut.as_ref()]
                        .into_iter()
                        .flatten()
                        .chain(self.recovered_object_cuts.iter())
                        .all(|c| c.cut_from.is_none_or(|(_, id)| id != cut_id))
            });
            if !retained && !resolved {
                self.saved_destination_claims.push(claim);
            }
        }
    }
    /// Records that the host acknowledged handing out `uid`'s workbook
    /// as encoded full-fidelity bytes (a browser download).
    pub(crate) fn record_exported_transfer_claims(&mut self, uid: u64) {
        let claims = self.exported_claim_snapshot(uid);
        self.commit_exported_claims(claims);
    }
    /// Encodes `uid`'s exported claims as pending, for a host whose
    /// delivery may still be cancelled (the browser save picker):
    /// returns the token the host answers with once delivery is known
    /// (`file.acknowledgeSaveBytes`). The snapshot is of the bytes as
    /// encoded, so edits while the picker is open neither add to nor
    /// remove from what a completed delivery claims.
    pub(crate) fn prepare_exported_transfer_claims(&mut self, uid: u64) -> u64 {
        self.next_acknowledgment = self.next_acknowledgment.saturating_add(1);
        let token = self.next_acknowledgment;
        let claims = self.exported_claim_snapshot(uid);
        self.pending_exported_claims.push((token, claims));
        // A host that never answers must not retain payloads without
        // bound; the oldest unanswered deliveries are forgotten, and
        // answering one then reports the unknown token.
        while self.pending_exported_claims.len() > 64 {
            self.pending_exported_claims.remove(0);
        }
        token
    }
    /// The host's answer for a prepared download: a completed
    /// delivery commits its claims, a cancelled or failed one leaves
    /// no claim and transfer recovery as it was. False when the token
    /// is unknown (already answered, or forgotten).
    pub(crate) fn acknowledge_exported_transfer_claims(&mut self, token: u64, delivered: bool) -> bool {
        let Some(at) = self.pending_exported_claims.iter().position(|(t, _)| *t == token) else { return false };
        let (_, claims) = self.pending_exported_claims.remove(at);
        if delivered {
            self.commit_exported_claims(claims);
        }
        true
    }
    /// A destination file was just opened as document `uid`: a
    /// retained claim for that file stands while the file still holds
    /// the insertion — recognised by id, or by content when import
    /// renumbered it, in which case the claim rebinds to the reopened
    /// document and its ids — and releases when the file no longer
    /// holds it, so the documented recovery (delete the copy there,
    /// save that removal) frees the source again. Only the opening
    /// itself is evidence: another open document's stale snapshot of
    /// the same path, from before the destination overwrote it, never
    /// releases the claim. An exported-bytes claim never releases
    /// this way: the downloaded copy is outside the session.
    pub(crate) fn note_destination_file_opened(&mut self, uid: u64, path: &str, wb: &Workbook) {
        let claims = std::mem::take(&mut self.saved_destination_claims);
        for mut claim in claims {
            if claim.exported || !claim.path.as_deref().is_some_and(|p| Self::same_file_path(p, path)) {
                self.saved_destination_claims.push(claim);
                continue;
            }
            let mut refs: Vec<model::ObjRef> = Vec::new();
            for (i, o) in claim.inserted.iter().enumerate() {
                if wb.sheets.iter().any(|sh| sh.has_object(*o)) {
                    refs.push(*o);
                } else if let Some(saved) = claim.saved_inserted.get(i) {
                    refs.extend(Self::inserted_candidates(saved, wb));
                }
            }
            refs.dedup();
            if !refs.is_empty() {
                claim.doc = uid;
                claim.inserted = refs;
                self.saved_destination_claims.push(claim);
            }
        }
    }
    /// A document just saved to `path`, writing `wb`: a retained claim
    /// for that file releases when what was written no longer holds
    /// the insertion. The claim's own document is judged by id, so
    /// deleting the copy and saving releases it even beside an
    /// identical twin; another document overwriting the file is
    /// judged by content, as its ids mean nothing for the insertion,
    /// and a copy it still holds rebinds the claim to it. Only the
    /// save itself is evidence, never a stale snapshot another open
    /// document holds of the path. An exported-bytes claim never
    /// releases this way.
    pub(crate) fn note_destination_file_saved(&mut self, uid: u64, path: &str, wb: &Workbook) {
        let claims = std::mem::take(&mut self.saved_destination_claims);
        for mut claim in claims {
            if claim.exported || !claim.path.as_deref().is_some_and(|p| Self::same_file_path(p, path)) {
                self.saved_destination_claims.push(claim);
                continue;
            }
            if claim.doc == uid {
                if claim.inserted.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o))) {
                    self.saved_destination_claims.push(claim);
                }
                continue;
            }
            let mut refs: Vec<model::ObjRef> = Vec::new();
            if claim.saved_inserted.is_empty() {
                refs.extend(claim.inserted.iter().copied().filter(|o| wb.sheets.iter().any(|sh| sh.has_object(*o))));
            } else {
                for saved in &claim.saved_inserted {
                    refs.extend(Self::inserted_candidates(saved, wb));
                }
            }
            refs.dedup();
            if !refs.is_empty() {
                claim.doc = uid;
                claim.inserted = refs;
                self.saved_destination_claims.push(claim);
            }
        }
    }
    /// Claim bookkeeping as a workbook closes, for the transfers it was
    /// the source of: remember cuts whose deletion stands in its saved
    /// file, so a destination closing later retains no claim that guards
    /// nothing, and drop claims that deletion resolves. A saved file
    /// that still holds the originals keeps its claim (the close guard
    /// refuses that close; a direct close must not drop it either). An
    /// exported-bytes claim whose destination is still open stands even
    /// then: undoing the paste there could re-arm the payload beside
    /// the downloaded copy. It drops when that destination closes (see
    /// [`Session::retain_saved_destination_claim`]). A same-workbook
    /// exported claim stands as its workbook closes without the
    /// insertion saved: the payload it returns must not redirect
    /// beside the downloaded copy.
    fn resolve_claims_on_source_close(&mut self, d: &DocState) {
        let saved_holds = |refs: &[model::ObjRef]| refs.iter().any(|o| d.saved.sheets.iter().any(|sh| sh.has_object(*o)));
        let mut closed_cuts = Vec::new();
        for clip in self
            .transfer_pastes
            .iter()
            .map(|t| &t.clip)
            .chain(self.saved_destination_claims.iter().map(|c| &c.clip))
            .chain(self.pending_exported_claims.iter().flat_map(|(_, claims)| claims.iter().map(|c| &c.clip)))
            .chain(self.object_clipboard.iter())
            .chain(self.undone_object_cut.iter())
            .chain(self.recovered_object_cuts.iter())
        {
            if let Some((source, cut_id)) = clip.cut_from
                && source == d.uid
                && !saved_holds(&clip_originals(clip))
            {
                closed_cuts.push(cut_id);
            }
        }
        for cut_id in closed_cuts {
            self.closed_source_cuts.insert(cut_id);
            // The restored mark described an undo this close discarded:
            // the saved file lacks the originals, so a destination
            // closing unsaved later returns the payload as pending
            // instead of suspending it behind a redo step that went
            // with this workbook. A saved file holding the originals
            // keeps the mark, and the guard with it.
            self.restored_object_cuts.remove(&cut_id);
        }
        let docs = &self.docs;
        self.saved_destination_claims.retain(|c| {
            !c.clip.cut_from.is_some_and(|(source, _)| source == d.uid)
                || saved_holds(&clip_originals(&c.clip))
                || (c.exported && (c.doc == d.uid || docs.iter().any(|open| open.uid == c.doc)))
        });
    }
    /// This workbook's own pending or suspended cut as it closes, so a
    /// payload returning from a discarded paste finds the clipboard as
    /// the discard leaves it: a pending cut whose deletion was never
    /// saved is cancelled, as its originals are back in the saved
    /// workbook; a suspended cut whose restoration was never saved
    /// becomes pending again (queued behind a cell copy or another
    /// returned cut), as the saved workbook does not hold the originals.
    fn reconcile_own_cut_on_close(&mut self, d: &DocState, saved_pos: Option<usize>) {
        let originals = clip_originals;
        let saved_holds = |refs: &[model::ObjRef]| refs.iter().any(|o| d.saved.sheets.iter().any(|sh| sh.has_object(*o)));
        if let Some(clip) = self.object_clipboard.clone()
            && let Some((source, cut_id)) = clip.cut_from
            && source == d.uid
        {
            let cut_at = d.undo.iter().position(|e| e.object_cuts.iter().any(|(id, _, _)| *id == cut_id));
            let discarded = match (saved_pos, cut_at) {
                (Some(pos), Some(at)) => at >= pos,
                _ => saved_holds(&originals(&clip)),
            };
            if discarded {
                self.object_clipboard = None;
                self.restored_object_cuts.insert(cut_id);
            }
        }
        if let Some(clip) = self.undone_object_cut.clone()
            && let Some((source, cut_id)) = clip.cut_from
            && source == d.uid
        {
            // The redo step that could reapply the deletion goes with the
            // workbook: either the saved workbook holds the originals and
            // the payload is obsolete, or it does not and the cut is
            // pending again, as the discard took the restoration back.
            self.undone_object_cut = None;
            if saved_holds(&originals(&clip)) {
                self.restored_object_cuts.insert(cut_id);
            } else if self.clipboard.is_none() && self.object_clipboard.is_none() {
                self.restored_object_cuts.remove(&cut_id);
                self.spent_object_cuts.remove(&cut_id);
                self.object_clipboard = Some(clip);
            } else {
                // Behind another returned cut, or behind a cell copy the
                // person is still holding: queue it rather than lose it.
                // It promotes when that copy is pasted or cleared.
                self.restored_object_cuts.remove(&cut_id);
                self.spent_object_cuts.remove(&cut_id);
                if !self.recovered_object_cuts.iter().any(|c| c.cut_from.is_some_and(|(_, id)| id == cut_id)) {
                    self.recovered_object_cuts.push(clip);
                }
            }
        }
    }
    /// Closing a workbook discards its unsaved edits, and object transfers
    /// those edits carried must not outlive the discard: a paste this
    /// workbook accepted but never saved is not a durable acceptance, so
    /// its acknowledgment is retracted and its payload returns (pending
    /// while the originals stand deleted, suspended while an undo restored
    /// them), instead of the stale acknowledgment blocking every later
    /// recovery. A pending cut from this workbook whose deletion was never
    /// saved is cancelled, as its originals are back in the saved workbook;
    /// a suspended cut whose restoration was never saved becomes pending
    /// again, as the saved workbook does not hold the originals. Transfers
    /// the saved workbook already holds stand.
    fn retract_discarded_transfers(&mut self, d: &DocState) {
        let ids_before = self.clipboard_ids();
        // Where the saved workbook stands in the undo chain: edits before
        // that point are in it, edits from there on are discarded. `None`
        // when the saved state left the chain (an undo past it, then a new
        // edit): the objects themselves then tell, by id.
        let saved_pos = if Arc::ptr_eq(&d.saved, &d.wb) { Some(d.undo.len()) } else { d.undo.iter().position(|e| Arc::ptr_eq(&e.wb, &d.saved)) };
        let saved_holds = |refs: &[model::ObjRef]| refs.iter().any(|o| d.saved.sheets.iter().any(|sh| sh.has_object(*o)));
        let current_holds = |refs: &[model::ObjRef]| refs.iter().any(|o| d.wb.sheets.iter().any(|sh| sh.has_object(*o)));
        let originals = clip_originals;
        self.reconcile_own_cut_on_close(d, saved_pos);
        self.reconcile_discarded_source_cuts(d, saved_pos);
        // Pastes this workbook committed: from the session registry (which
        // outlives bounded undo history), both history stacks (a saved
        // paste undone since stands on the redo stack, and discarding that
        // undo restores the saved insertion) and any still-pending record.
        // Deduplicated by cut and inserted ids, keeping the earliest
        // sequence, so an explicit clear after the paste itself is told
        // from one before it however undo rewrote the record since.
        let mut pastes: Vec<(ObjectClipboard, Vec<model::ObjRef>, u64)> = Vec::new();
        let collect =
            |clip: ObjectClipboard, inserted: Vec<model::ObjRef>, seq: u64, pastes: &mut Vec<(ObjectClipboard, Vec<model::ObjRef>, u64)>| {
                if let Some(slot) = pastes.iter_mut().find(|(c, i, _)| c.cut_from == clip.cut_from && *i == inserted) {
                    slot.2 = slot.2.min(seq);
                } else {
                    pastes.push((clip, inserted, seq));
                }
            };
        let registered: Vec<TransferPaste> = self.transfer_pastes.extract_if(.., |t| t.doc == d.uid).collect();
        for t in registered {
            collect(t.clip, t.inserted, t.seq, &mut pastes);
        }
        for e in d.undo.iter().chain(&d.redo) {
            for paste in &e.object_pastes {
                collect(paste.clip.clone(), paste.inserted.clone(), paste.ord, &mut pastes);
            }
        }
        let pending: Vec<PendingPaste> = self.pending_paste_cuts.extract_if(.., |p| p.doc == d.uid).collect();
        for p in pending {
            collect(p.clip, p.inserted, p.seq, &mut pastes);
        }
        self.pending_cut_records.retain(|p| p.doc != d.uid);
        // Latest first, so the most recent transfer is the one whose
        // payload takes the clipboard; earlier ones queue behind it.
        pastes.sort_by_key(|(_, _, seq)| std::cmp::Reverse(*seq));
        for (clip, inserted, seq) in pastes {
            let Some((source, cut_id)) = clip.cut_from else { continue };
            // An acknowledged download of this workbook holds the
            // insertion durably too, although its saved snapshot never
            // moved: discarding the live insertion must not return the
            // payload beside the downloaded copy.
            let exported = self
                .saved_destination_claims
                .iter()
                .any(|c| c.exported && c.doc == d.uid && c.clip.cut_from == clip.cut_from && c.inserted == inserted);
            let in_file = saved_holds(&inserted);
            let in_saved = in_file || exported;
            let in_current = current_holds(&inserted);
            if in_saved {
                // The saved workbook holds the insertion: the acceptance
                // is durable, and closing this workbook must not drop
                // the claim with its registry records: the source is
                // still guarded against saving or closing with the
                // originals back beside the copy in this file.
                if in_file {
                    self.retain_saved_destination_claim(d, &clip, &inserted, seq);
                } else if clip.cut_from.is_some_and(|(_, id)| self.closed_source_cuts.contains(&id)) {
                    // Only the downloaded copy holds it, and the source
                    // already closed with its deletion saved: with the
                    // destination closing too, the exported claim guards
                    // nothing and drops with the payload it retained.
                    self.saved_destination_claims.retain(|c| c.clip.cut_from != clip.cut_from || c.inserted != inserted);
                }
                // When the current workbook no longer does
                // (the paste was undone and that removal never saved),
                // discarding the undo restores the saved copy, so any
                // payload the undo re-armed is consumed again rather than
                // landing beside it.
                self.committed_object_cuts.insert(cut_id);
                if !in_current {
                    if self.object_clipboard.as_ref().and_then(|c| c.cut_from).is_some_and(|(_, id)| id == cut_id) {
                        self.object_clipboard = None;
                    }
                    if self.undone_object_cut.as_ref().and_then(|c| c.cut_from).is_some_and(|(_, id)| id == cut_id) {
                        self.undone_object_cut = None;
                    }
                    self.recovered_object_cuts.retain(|c| !c.cut_from.is_some_and(|(_, id)| id == cut_id));
                    self.mark_cut_spent(cut_id);
                }
                continue;
            }
            if !in_current {
                // Neither workbook holds the insertion: the paste was
                // undone and that removal saved, or rolled back. Its
                // payload was already re-armed or cleared then; the
                // discard changes nothing.
                continue;
            }
            // An unsaved insertion the discard takes back: the acceptance
            // was never durable, so its acknowledgment retracts.
            self.committed_object_cuts.remove(&cut_id);
            if self.clipboard_cleared_seq > seq {
                // The person explicitly cleared the clipboard after this
                // paste: closing the destination must not resurrect the
                // cleared cut, however empty the clipboard stands.
                if !self.redo_references_cut(cut_id) {
                    self.spent_object_cuts.remove(&cut_id);
                }
            } else if source == d.uid && saved_holds(&originals(&clip)) {
                // Cut and pasted back within this workbook, neither saved:
                // the originals stand in the saved workbook, so the payload
                // is obsolete rather than pending beside them. When the
                // deletion was saved and only the paste back was not, the
                // saved workbook lacks the originals and the payload
                // returns below instead of vanishing with the discard.
                self.restored_object_cuts.insert(cut_id);
                if !self.redo_references_cut(cut_id) {
                    self.spent_object_cuts.remove(&cut_id);
                }
            } else if self.clipboard.is_some() {
                // A newer cell copy is the person's current copy and is
                // not replaced — but it must not cost the unfinished
                // move its only payload either, when the source deletion
                // already stands saved. The payload queues behind the
                // cell copy and promotes when that copy is pasted (a
                // cell cut) or cleared, instead of vanishing with the
                // discard for want of an explicit Clear Clipboard.
                self.spent_object_cuts.remove(&cut_id);
                if self.object_clipboard.as_ref().and_then(|c| c.cut_from).is_none_or(|(_, id)| id != cut_id)
                    && !self.recovered_object_cuts.iter().any(|c| c.cut_from.is_some_and(|(_, id)| id == cut_id))
                {
                    self.recovered_object_cuts.push(clip);
                }
            } else {
                // The move never landed durably: the payload returns —
                // pending while the originals stand deleted, suspended or
                // queued while an undo restored them, queued behind a cut
                // another discarded paste already returned. Several
                // unsaved moves into this workbook each recover.
                self.spent_object_cuts.remove(&cut_id);
                if self.restored_object_cuts.contains(&cut_id) {
                    let held = self.undone_object_cut.as_ref().and_then(|c| c.cut_from).is_some_and(|(_, id)| id != cut_id);
                    if held {
                        self.recovered_object_cuts.push(clip);
                    } else {
                        self.suspend_restored_cut(clip);
                    }
                } else if self.object_clipboard.is_none() {
                    self.object_clipboard = Some(clip);
                } else if !self.recovered_object_cuts.iter().any(|c| c.cut_from.is_some_and(|(_, id)| id == cut_id)) {
                    self.recovered_object_cuts.push(clip);
                }
            }
        }
        self.resolve_claims_on_source_close(d);
        self.promote_recovered_cut();
        if self.clipboard_ids() != ids_before {
            self.clipboard_seq = self.clipboard_seq.saturating_add(1);
        }
        self.prune_restored_object_cuts();
    }
    /// Source cuts `d` made whose deletion closing it discards: the
    /// originals stand in the saved workbook again, so the transfer is
    /// over wherever its payload now lives — pending here, or only in a
    /// destination's history after that destination consumed it. Without
    /// this mark, closing that destination unsaved would return the
    /// payload beside the restored original. A deletion the saved
    /// workbook already holds is not restored, and its recovery stands.
    fn reconcile_discarded_source_cuts(&mut self, d: &DocState, saved_pos: Option<usize>) {
        let saved_holds = |refs: &[model::ObjRef]| refs.iter().any(|o| d.saved.sheets.iter().any(|sh| sh.has_object(*o)));
        for (at, e) in d.undo.iter().enumerate() {
            for (cut_id, _, _) in &e.object_cuts {
                let discarded = match saved_pos {
                    Some(pos) => at >= pos,
                    None => {
                        // The saved state left the chain: the originals
                        // themselves tell, through any payload still held.
                        let clip = self
                            .transfer_pastes
                            .iter()
                            .map(|t| &t.clip)
                            .chain(self.object_clipboard.iter())
                            .chain(self.undone_object_cut.iter())
                            .chain(self.recovered_object_cuts.iter())
                            .find(|c| c.cut_from.is_some_and(|(_, id)| id == *cut_id));
                        clip.is_some_and(|c| saved_holds(&clip_originals(c)))
                    }
                };
                if discarded {
                    self.restored_object_cuts.insert(*cut_id);
                    self.mark_cut_spent(*cut_id);
                } else {
                    // The deletion stands in the saved workbook (the
                    // originals were deleted again and that saved, say):
                    // an earlier restoration mark is stale, and the
                    // destination's acceptance is the transfer standing.
                    let clip = self
                        .transfer_pastes
                        .iter()
                        .map(|t| &t.clip)
                        .chain(self.object_clipboard.iter())
                        .chain(self.undone_object_cut.iter())
                        .chain(self.recovered_object_cuts.iter())
                        .find(|c| c.cut_from.is_some_and(|(_, id)| id == *cut_id));
                    if clip.is_some_and(|c| !saved_holds(&clip_originals(c))) {
                        self.restored_object_cuts.remove(cut_id);
                    }
                }
            }
        }
    }
    /// Every cut paste a destination committed that the session still
    /// records, from the registry, pending records and both history
    /// stacks, deduplicated by destination, cut and inserted objects,
    /// plus the retained claims (a saved destination that has closed, or
    /// an acknowledged download), flagged with how the insertion became
    /// durable.
    pub(crate) fn transfer_records(&self) -> Vec<(u64, ObjectClipboard, Vec<model::ObjRef>, Option<ClaimKind>)> {
        let mut records: Vec<(u64, ObjectClipboard, Vec<model::ObjRef>, Option<ClaimKind>)> = Vec::new();
        let mut collect = |doc: u64, clip: ObjectClipboard, inserted: Vec<model::ObjRef>, claim: Option<ClaimKind>| {
            if let Some(slot) = records.iter_mut().find(|(d, c, i, _)| *d == doc && c.cut_from == clip.cut_from && *i == inserted) {
                // An exported copy is durable outside the session even
                // when the destination file also holds the insertion.
                if claim == Some(ClaimKind::Exported) || slot.3.is_none() {
                    slot.3 = claim.or(slot.3);
                }
            } else {
                records.push((doc, clip, inserted, claim));
            }
        };
        for t in &self.transfer_pastes {
            collect(t.doc, t.clip.clone(), t.inserted.clone(), None);
        }
        for pending in &self.pending_paste_cuts {
            collect(pending.doc, pending.clip.clone(), pending.inserted.clone(), None);
        }
        for d in &self.docs {
            for e in d.undo.iter().chain(&d.redo) {
                for paste in &e.object_pastes {
                    collect(d.uid, paste.clip.clone(), paste.inserted.clone(), None);
                }
            }
        }
        for claim in &self.saved_destination_claims {
            collect(
                claim.doc,
                claim.clip.clone(),
                claim.inserted.clone(),
                Some(if claim.exported { ClaimKind::Exported } else { ClaimKind::SavedFile }),
            );
        }
        // A download encoded but not yet acknowledged as delivered
        // guards like a delivered one until the host answers, so the
        // cut cannot be redirected beside a copy that may still land.
        for (_, claims) in &self.pending_exported_claims {
            for claim in claims {
                collect(claim.doc, claim.clip.clone(), claim.inserted.clone(), Some(ClaimKind::Exported));
            }
        }
        records
    }
    /// Saving `uid` must not leave a cut transfer durably in two files:
    /// when the originals stand back in their workbook (its cut undone, or
    /// closed discarding the deletion) a destination holding the insertion
    /// cannot save it, and the source cannot save the restored originals
    /// beside an insertion another workbook already saved — including a
    /// destination that saved it and has since closed, whose claim is
    /// retained. Deleting the copy on one side (and, for a saved
    /// destination, saving that removal), or cutting the originals again,
    /// releases it. A transfer within one workbook cannot land in two
    /// files, so it is not guarded here.
    pub(crate) fn check_transfer_save(&self, uid: u64) -> Result<()> {
        let holds = |wb: &Workbook, refs: &[model::ObjRef]| refs.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o)));
        for (doc, clip, inserted, claim) in self.transfer_records() {
            let Some((source, cut_id)) = clip.cut_from else { continue };
            // A transfer within one workbook cannot land in two files,
            // unless a downloaded copy of it already left the session.
            if (source == doc && claim != Some(ClaimKind::Exported)) || !self.restored_object_cuts.contains(&cut_id) {
                continue;
            }
            let dest = self.docs.iter().find(|d| d.uid == doc);
            let originals = clip_originals(&clip);
            // The originals stand back: in the source workbook while it is
            // open, or in its saved file when closing it discarded the
            // deletion. Deleted again since, the transfer stands instead.
            let originals_stand = match self.docs.iter().find(|d| d.uid == source) {
                Some(d) => holds(&d.wb, &originals),
                // A source that closed with its deletion saved left no
                // originals in its file, whatever restoration mark an
                // earlier undo left behind.
                None => !self.closed_source_cuts.contains(&cut_id),
            };
            if !originals_stand {
                continue;
            }
            // An insertion the saved file already holds — or an
            // acknowledged download already handed out — landed before
            // the originals came back: the source side is guarded
            // instead, and re-saving this workbook creates nothing new.
            if doc == uid
                && claim != Some(ClaimKind::Exported)
                && dest.is_some_and(|dest| holds(&dest.wb, &inserted) && !holds(&dest.saved, &inserted))
            {
                return Err(EngineError::Other(
                    "This workbook holds objects cut from another workbook whose originals are back there; saving would leave the transfer in both files. Delete the pasted objects, or cut the originals again, then save.".into(),
                ));
            }
            if source == uid && (claim.is_some() || dest.is_some_and(|dest| holds(&dest.saved, &inserted))) {
                return Err(EngineError::Other(
                    "The cut objects are already saved in another workbook; saving this workbook with the originals back would leave the transfer in both files. Delete the originals, then save.".into(),
                ));
            }
        }
        Ok(())
    }
    /// Closing the source workbook while its saved file still holds the
    /// originals — the deletion unsaved and discarded by the close, or
    /// the cut undone back to the saved state — leaves the originals in
    /// its file: when a destination already saved the insertion (and
    /// whether or not it is still open), that leaves the transfer in
    /// both files, so the close is refused until the originals are
    /// deleted and that deletion saved. A destination that has not
    /// saved yet is guarded at its own save.
    pub(crate) fn check_transfer_close(&self, uid: u64) -> Result<()> {
        let Some(d) = self.docs.iter().find(|d| d.uid == uid) else { return Ok(()) };
        let holds = |wb: &Workbook, refs: &[model::ObjRef]| refs.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o)));
        for (doc, clip, inserted, claim) in self.transfer_records() {
            let Some((source, _)) = clip.cut_from else { continue };
            if source != uid || (doc == uid && claim != Some(ClaimKind::Exported)) {
                continue;
            }
            let originals = clip_originals(&clip);
            let dest_saved = claim.is_some() || self.docs.iter().find(|dest| dest.uid == doc).is_some_and(|dest| holds(&dest.saved, &inserted));
            if holds(&d.saved, &originals) && dest_saved {
                return Err(EngineError::Other(
                    "The cut objects are already saved in another workbook; closing this workbook would leave the originals in its file and the transfer in both. Delete the originals and save this workbook before closing.".into(),
                ));
            }
        }
        Ok(())
    }
    /// Object ids for new objects in the active workbook: free in its
    /// current and saved states (see [`DocState::free_object_ids`]) and
    /// not cited by a transfer record for this workbook — neither an
    /// inserted id a destination record still names nor an original id
    /// a source record still names. A successor object reusing such an
    /// id would be mistaken for the transfer's insertion (or original)
    /// by the presence tests that decide whether a discarded
    /// destination returns its payload and whether a save is guarded.
    pub(crate) fn free_object_ids(&self, count: usize) -> Vec<u32> {
        let Some(d) = self.active() else { return Vec::new() };
        let mut reserved: std::collections::HashSet<u32> = Default::default();
        for t in self.transfer_pastes.iter().chain(&self.saved_destination_claims) {
            if t.doc == d.uid {
                reserved.extend(t.inserted.iter().map(|o| o.id));
            }
            if t.clip.cut_from.is_some_and(|(source, _)| source == d.uid) {
                reserved.extend(clip_originals(&t.clip).iter().map(|o| o.id));
            }
        }
        for pending in &self.pending_paste_cuts {
            if pending.doc == d.uid {
                reserved.extend(pending.inserted.iter().map(|o| o.id));
            }
            if pending.clip.cut_from.is_some_and(|(source, _)| source == d.uid) {
                reserved.extend(clip_originals(&pending.clip).iter().map(|o| o.id));
            }
        }
        for claim in self.pending_exported_claims.iter().flat_map(|(_, claims)| claims) {
            if claim.doc == d.uid {
                reserved.extend(claim.inserted.iter().map(|o| o.id));
            }
            if claim.clip.cut_from.is_some_and(|(source, _)| source == d.uid) {
                reserved.extend(clip_originals(&claim.clip).iter().map(|o| o.id));
            }
        }
        d.free_object_ids(count, &reserved)
    }
    /// The next object id for a new object in the active workbook (see
    /// [`Session::free_object_ids`]).
    pub(crate) fn next_object_id(&self) -> u32 {
        self.free_object_ids(1).first().copied().unwrap_or(u32::MAX)
    }
    /// The copy identities of the recovered cuts queued behind the
    /// clipboard, oldest first: a front end tells a queued cut promoted
    /// behind the one a command spent from a fresh cut that command
    /// made, which it must note as a new copy instead.
    pub fn queued_recovered_cut_ids(&self) -> Vec<u64> {
        self.recovered_object_cuts.iter().map(|c| c.id).collect()
    }
    /// The copy identities of every cut payload the session already
    /// holds before a command runs — queued recovered cuts, and cuts a
    /// destination committed whose payload closing or undoing that
    /// destination would return directly, never queued. A front end
    /// tells such a recovery during a command from a fresh cut the
    /// command itself made, which it must note as a new copy instead.
    pub fn recoverable_cut_ids(&self) -> Vec<u64> {
        // Identities only, gathered without cloning the payloads a
        // transfer record carries: a front end asks before commands
        // that spend a published cut, and the answer is a set of ids.
        let mut ids = self.queued_recovered_cut_ids();
        let mut seen: std::collections::HashSet<u64> = ids.iter().copied().collect();
        let mut note = |clip: &ObjectClipboard, ids: &mut Vec<u64>| {
            if clip.cut_from.is_some() && seen.insert(clip.id) {
                ids.push(clip.id);
            }
        };
        for transfer in self.transfer_pastes.iter().chain(&self.saved_destination_claims) {
            note(&transfer.clip, &mut ids);
        }
        for claim in self.pending_exported_claims.iter().flat_map(|(_, claims)| claims) {
            note(&claim.clip, &mut ids);
        }
        for pending in &self.pending_paste_cuts {
            note(&pending.clip, &mut ids);
        }
        for d in &self.docs {
            for e in d.undo.iter().chain(&d.redo) {
                for paste in &e.object_pastes {
                    note(&paste.clip, &mut ids);
                }
            }
        }
        ids
    }
    /// Moves the oldest queued recovered cut into place when the clipboard
    /// is free: pending while its originals stand deleted, suspended while
    /// an undo restored them. Called as each returned cut is pasted or
    /// resolved, so several cuts one discarded workbook returned each land
    /// once instead of only the most recent surviving.
    pub(crate) fn promote_recovered_cut(&mut self) {
        while self.clipboard.is_none() && self.object_clipboard.is_none() && !self.recovered_object_cuts.is_empty() {
            let clip = self.recovered_object_cuts.remove(0);
            let Some((_, cut_id)) = clip.cut_from else { continue };
            if self.restored_object_cuts.contains(&cut_id) {
                let held = self.undone_object_cut.as_ref().and_then(|c| c.cut_from).is_some_and(|(_, id)| id != cut_id);
                if held {
                    self.recovered_object_cuts.insert(0, clip);
                    break;
                }
                self.suspend_restored_cut(clip);
                // Suspended (or dropped, its source redo gone): the next
                // queued cut may still take the clipboard.
                continue;
            }
            self.object_clipboard = Some(clip);
        }
    }
    /// A new blank workbook titled `BookN`.
    pub fn new_workbook(&mut self) -> usize {
        let n = (1..).find(|n| !self.docs.iter().any(|d| d.title == format!("Book{n}") && d.path.is_none())).unwrap_or(1);
        let mut wb = Workbook::new();
        wb.region = self.region();
        wb.props.author = self.prefs.user_name.clone();
        // A new workbook uses the application preference; existing workbooks
        // retain the widths stored in their own sheets.
        let width = self.prefs.new_workbook_column_width();
        for sheet in &mut wb.sheets {
            Arc::make_mut(sheet).default_col_width = width;
        }
        for _ in 1..self.prefs.sheets_in_new_workbook.clamp(1, 255) {
            let name = wb.next_sheet_name();
            let mut sheet = gridcraft_model::Sheet::new(name);
            sheet.default_col_width = width;
            wb.sheets.push(Arc::new(sheet));
        }
        // Apply the preference only when creating a blank workbook.
        // Opening an existing workbook must preserve its saved sheet zooms.
        // While a debug run is paused, its own zoom change is not the person's choice: it goes
        // back if the run is discarded, and a workbook made now must not keep it.
        let zoom = match self.macro_debug.as_ref().filter(|d| !d.stepping()) {
            Some(d) => d.rollback_default_zoom(),
            None => self.prefs.default_zoom,
        }
        .clamp(10, 400);
        for sheet in &mut wb.sheets {
            Arc::make_mut(sheet).zoom = zoom;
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

    fn ensure_command_enabled(&self, id: &str, spec: &CommandSpec) -> Result<()> {
        (spec.enabled)(self).map_err(|why| EngineError::Disabled(id.to_string(), why))
    }

    fn ensure_command_unlocked(&self, id: &str, query: bool) -> Result<()> {
        let locked = self.active().is_some_and(|d| self.macro_debug.as_ref().is_some_and(|m| m.locks(d.uid) && !m.stepping()));
        if locked && !macros::debug::runs_while_locked(id, query) {
            Err(EngineError::Disabled(id.to_string(), macros::debug::BUSY.into()))
        } else {
            Ok(())
        }
    }

    fn prepare_command(&mut self, id: &str) -> Result<(&'static CommandSpec, bool)> {
        let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        self.ensure_command_enabled(id, spec)?;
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
        self.ensure_command_unlocked(id, query)?;
        Ok((spec, query))
    }

    fn record_and_journal(
        &mut self,
        id: &str,
        params: &Json,
        result: &Result<Json>,
        journal_recording: (bool, bool),
        recording_context: (Option<(u64, usize, String, Selection)>, usize),
        before: Option<&(u64, Arc<Workbook>, Selection)>,
    ) {
        let (journals, records_script) = journal_recording;
        let (place, requests_before) = recording_context;
        if !(journals || records_script) || result.is_err() {
            return;
        }
        let opened_dialog = self.ui_requests.get(requests_before..).is_some_and(|new| new.iter().any(|q| matches!(q, UiRequest::Dialog(..))));
        let changed = before.is_some_and(|(uid, wb, _)| self.docs.iter().any(|d| d.uid == *uid && !Arc::ptr_eq(&d.wb, wb)));
        if let Some((doc, sheet, sheet_name, selection)) = place.filter(|_| (!opened_dialog || changed) && !record::NOT_RECORDED.contains(&id))
            && let Some(rec) = self.recorder.as_mut()
        {
            let params = match result {
                Ok(r) if params.is_object() => record::with_toggle_state(id, cmd::journal_params(params), r),
                _ => cmd::journal_params(params),
            };
            let kept = rec.push(record::RecordedStep { doc, sheet, sheet_name, selection, id: id.to_string(), params });
            if let Some(ran) = self.script_ran.take()
                && kept
                && matches!(id, "automate.runScript" | "macro.run")
            {
                rec.attach_ran(ran);
            }
        }
        if journals && self.journal_paused == 0 {
            self.push_journal(id, cmd::journal_params(params));
        }
    }

    /// Runs a command by id. Undoable commands record a history step when the workbook changed,
    /// unless an undo group is open on the document (the group then makes the step).
    /// Panics inside commands are caught and reported; the workbook is restored.
    pub fn execute(&mut self, id: &str, params: Json) -> Result<Json> {
        // A clipboard change made outside a command (a front end clearing it) is
        // independent of any open group: a rollback must not undo it.
        if self.depth == 0 {
            self.note_clipboard_change(None);
            self.log_direct_clipboard_change(None);
            self.frame_history_id = history_id_now();
        }
        let (spec, query) = self.prepare_command(id)?;
        // Independent preference commands during a paused debug run must survive
        // a later macro rollback. Steps execute with the debugger's machine out.
        let external_zoom = (self.depth == 0 && id != "macro.debug" && self.macro_debug.as_ref().is_some_and(|d| !d.stepping()))
            .then_some((self.prefs.default_zoom, self.default_zoom_writes));
        let mut before = self.active().map(|d| (d.uid, d.wb.clone(), d.selection.clone()));
        // A dry run inside this command that a panic cuts short leaves journaling paused and its
        // touch log open; the panic branch puts both back.
        let paused_before = self.journal_paused;
        let params = if params.is_null() { Json::Object(Default::default()) } else { params };
        let (first_group, group_epoch) = (self.next_group, self.group_epoch);
        let cut_before = self.object_clipboard.as_ref().and_then(|c| c.cut_from).map(|(_, id)| id);
        // A panic takes back the deferred paste records and spent-cut marks this
        // command made, with the workbook and history it restores.
        let pending_before = self.pending_paste_cuts.len();
        let transfers_before = self.transfer_pastes.clone();
        let claims_before = self.saved_destination_claims.clone();
        let pending_claims_before = self.pending_exported_claims.clone();
        let closed_sources_before = self.closed_source_cuts.clone();
        let recovered_before = self.recovered_object_cuts.clone();
        let cleared_before = self.clipboard_cleared_seq;
        let pending_cuts_before = self.pending_cut_records.len();
        let spent_before = self.spent_object_cuts.clone();
        let committed_before = self.committed_object_cuts.clone();
        let restored_before = self.restored_object_cuts.clone();
        let clipboard_before = (self.clipboard_seq, self.clipboard_ids());
        // Whether a group was open on the document before the command, and how long its history was.
        let start = before.as_ref().and_then(|(uid, ..)| self.docs.iter().find(|d| d.uid == *uid).map(|d| (self.in_group(*uid), d.undo.len())));
        // A command that panics leaves the history as it found it: the steps commands nested in it
        // made or undid, and the redo history they cleared, come back. A length is not enough,
        // because a nested `edit.undo` removes entries. A query runs nothing that changes the
        // history (`every_query_leaves_the_history_alone` runs each one), so it needs no
        // copy; front ends run queries all the time.
        let mut history_before = before.as_ref().filter(|_| !query).and_then(|(uid, ..)| {
            #[cfg(test)]
            tests::HISTORY_COPIES.with(|n| n.set(n.get().saturating_add(1)));
            self.docs.iter().find(|d| d.uid == *uid).map(|d| (d.undo.clone(), d.redo.clone()))
        });
        // The groups open on the document before the command (usually none), for the same reason.
        let mut groups_before: Vec<(u64, String, Arc<Workbook>, Selection)> = match &before {
            Some((uid, ..)) => {
                self.groups.iter().filter(|g| g.doc == *uid).map(|g| (g.id, g.label.clone(), g.wb.clone(), g.selection.clone())).collect()
            }
            None => Vec::new(),
        };
        // The recorder keeps top-level calls with the place they ran in.
        let place = (self.journal_nesting == 0 && self.recorder.is_some()).then(|| match self.active() {
            Some(d) => (d.uid, d.wb.active_sheet(), d.wb.active().map(|sh| sh.name.clone()).unwrap_or_default(), d.selection.clone()),
            None => (0, 0, String::new(), Selection::default()),
        });
        let doc_uid = before.as_ref().map(|(uid, ..)| *uid);
        let requests_before = self.ui_requests.len();
        let marked = doc_uid.zip(start).map(|(uid, (_, len))| (uid, len));
        self.marks.extend(marked);
        self.region_frames.push(before.as_ref().map(|(uid, wb, _)| (*uid, wb.clone())));
        // Only the outermost command is journaled: the commands it runs for itself are part of it,
        // so replaying the journal or a recorded script doesn't run them and then the command again.
        let journals = spec.journal && self.journal_nesting == 0;
        // Run Script writes its own composite journal entry, but remains one recorder step with
        // the exact commands it ran attached for the macro recorder.
        let records_script = id == "automate.runScript" && self.journal_nesting == 0;
        // A panic leaves the counter as it was, also when a command raised it by hand (Run Script).
        let nesting_before = self.journal_nesting;
        self.depth = self.depth.saturating_add(1);
        if spec.journal {
            self.journal_nesting = self.journal_nesting.saturating_add(1);
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (spec.run)(self, &params)));
        self.depth = self.depth.saturating_sub(1);
        if spec.journal {
            self.journal_nesting = self.journal_nesting.saturating_sub(1);
        }
        // A failed command's automatic group rollback can also rebind its starting snapshot.
        // Keep the command frame alive until that rollback has restored the regional content.
        if matches!(&result, Ok(Err(_))) {
            self.rollback_groups_from(first_group);
        }
        // A nested app.region call only reinterprets the same content. Carry that identity
        // into this command's before/rollback snapshots instead of recording a false edit.
        if let (Some((uid, wb, _)), Some(Some((frame_uid, regional)))) = (&mut before, self.region_frames.pop())
            && *uid == frame_uid
            && !Arc::ptr_eq(wb, &regional)
        {
            Self::rebind_command_snapshots(&mut history_before, &mut groups_before, wb, &regional);
            *wb = regional;
        }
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
                self.pending_paste_cuts.truncate(pending_before);
                self.transfer_pastes = transfers_before;
                self.saved_destination_claims = claims_before;
                self.pending_exported_claims = pending_claims_before;
                self.closed_source_cuts = closed_sources_before;
                self.recovered_object_cuts = recovered_before;
                self.clipboard_cleared_seq = cleared_before;
                self.pending_cut_records.truncate(pending_cuts_before);
                self.spent_object_cuts = spent_before;
                self.committed_object_cuts = committed_before;
                self.restored_object_cuts = restored_before;
                self.journal_nesting = nesting_before;
                let group_open = before.as_ref().is_some_and(|(uid, ..)| self.groups.iter().any(|g| g.doc == *uid));
                let region = self.region();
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
                    // The application option survives rollback even when content changed first.
                    d.apply_region(region);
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
        self.record_and_journal(id, &params, &result, (journals, records_script), (place, requests_before), before.as_ref());
        // Recently Used follows every journaled command that succeeded, at any depth: the steps a
        // script or another command runs enter formulas as well.
        if spec.journal && result.is_ok() && self.journal_paused == 0 {
            recent::note(&mut self.prefs.recent_functions, id, &params);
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
                }
                // A command that runs other commands (Subtotal, From Text/CSV, Remove Duplicates)
                // is one step: the steps its nested commands made are taken back here.
                if let Some((_, len)) = start {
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
        if let Some((before_zoom, before_writes)) = external_zoom {
            macros::debug::note_external_zoom(self, (before_zoom, before_writes));
        }
        self.sync_object_cut(cut_before, self.frame_history_id);
        // Who changed the clipboard, for a later group rollback: the innermost group
        // open on this command's document, a group this command opened and closed on
        // it, or nobody (an independent change, even while a group is open elsewhere).
        let owner = doc_uid.and_then(|uid| {
            self.groups
                .iter()
                .rev()
                .find(|g| g.doc == uid)
                .map(|g| (g.id, g.doc))
                .or_else(|| self.last_ended_group.filter(|(id, doc)| *doc == uid && *id >= first_group))
        });
        self.note_clipboard_change(owner);
        if (self.clipboard_seq, self.clipboard_ids()) != clipboard_before {
            self.push_clipboard_log(owner);
        }
        if self.depth == 0 && self.groups.is_empty() {
            self.clipboard_log.clear();
        }
        result
    }

    /// The identities of what the clipboard holds now.
    pub(crate) fn clipboard_ids(&self) -> ClipboardIds {
        (
            self.clipboard.as_ref().map(|c| c.id),
            self.object_clipboard.as_ref().map(|c| (c.id, c.pastes)),
            self.undone_object_cut.as_ref().map(|c| c.id),
            // The recovery queue is part of the clipboard state a group
            // rollback restores: a queue-only change (closing a workbook
            // queues a returned cut behind the current copy) is a
            // clipboard change of its own, logged under its maker, even
            // when the active slots stand unchanged.
            self.recovered_object_cuts.iter().map(|c| c.id).collect(),
        )
    }

    /// Records `owner` as who last changed the clipboard, when it has changed since
    /// last noted. Restoring the same contents is not a change.
    fn note_clipboard_change(&mut self, owner: Option<(u64, u64)>) {
        let ids = self.clipboard_ids();
        if ids != self.clipboard_seen {
            self.clipboard_seen = ids;
            self.clipboard_owner = owner;
        }
    }

    /// Logs the clipboard state as it stands, made by `owner`, for a later group
    /// rollback (see [`ClipboardChange`]).
    fn push_clipboard_log(&mut self, owner: Option<(u64, u64)>) {
        self.clipboard_log.push(ClipboardChange {
            seq: self.clipboard_seq,
            owner,
            clipboard: self.clipboard.clone(),
            object_clipboard: self.object_clipboard.clone(),
            undone_object_cut: self.undone_object_cut.clone(),
            recovered_object_cuts: self.recovered_object_cuts.clone(),
            clipboard_cleared_seq: self.clipboard_cleared_seq,
            ids: self.clipboard_ids(),
        });
        // Coalesce superseded snapshots: a rollback needs, per open group, only
        // the latest state an independent change left after that group began
        // (its starting state is kept on the group itself), plus the latest
        // entry overall so a direct change can tell it is already logged. A
        // macro copying a large range a thousand times inside one group
        // therefore retains a bounded number of clipboard payloads, not one
        // per copy.
        let groups: Vec<(u64, u64, u64)> = self.groups.iter().map(|g| (g.id, g.doc, g.clipboard_seq)).collect();
        let needed: std::collections::HashSet<u64> = groups
            .iter()
            .filter_map(|(gid, gdoc, gseq)| {
                self.clipboard_log.iter().rev().find(|c| c.seq > *gseq && !c.owner.is_some_and(|(id, doc)| doc == *gdoc && id >= *gid)).map(|c| c.seq)
            })
            .collect();
        let last = self.clipboard_log.last().map(|c| c.seq);
        self.clipboard_log.retain(|c| needed.contains(&c.seq) || Some(c.seq) == last);
    }

    /// Drops restored-cut marks nothing references any more (see
    /// [`Session::restored_object_cuts`]), so the set stays bounded by the
    /// clipboards, logs, groups and history steps that could still revive one.
    pub(crate) fn prune_restored_object_cuts(&mut self) {
        if self.restored_object_cuts.is_empty() && self.closed_source_cuts.is_empty() {
            return;
        }
        let mut referenced: std::collections::HashSet<u64> = Default::default();
        fn note(referenced: &mut std::collections::HashSet<u64>, clip: &Option<ObjectClipboard>) {
            if let Some((_, id)) = clip.as_ref().and_then(|c| c.cut_from) {
                referenced.insert(id);
            }
        }
        note(&mut referenced, &self.object_clipboard);
        note(&mut referenced, &self.undone_object_cut);
        for clip in &self.recovered_object_cuts {
            note(&mut referenced, &Some(clip.clone()));
        }
        for transfer in self.transfer_pastes.iter().chain(&self.saved_destination_claims) {
            note(&mut referenced, &Some(transfer.clip.clone()));
        }
        for claim in self.pending_exported_claims.iter().flat_map(|(_, claims)| claims) {
            note(&mut referenced, &Some(claim.clip.clone()));
        }
        for change in &self.clipboard_log {
            note(&mut referenced, &change.object_clipboard);
            note(&mut referenced, &change.undone_object_cut);
            for clip in &change.recovered_object_cuts {
                note(&mut referenced, &Some(clip.clone()));
            }
        }
        for g in &self.groups {
            note(&mut referenced, &g.object_clipboard);
            note(&mut referenced, &g.undone_object_cut);
            for clip in &g.recovered_object_cuts {
                note(&mut referenced, &Some(clip.clone()));
            }
        }
        for pending in &self.pending_paste_cuts {
            note(&mut referenced, &Some(pending.clip.clone()));
        }
        for pending in &self.pending_cut_records {
            referenced.insert(pending.id);
        }
        for d in &self.docs {
            for e in d.undo.iter().chain(&d.redo) {
                for (id, _, _) in &e.object_cuts {
                    referenced.insert(*id);
                }
                for paste in &e.object_pastes {
                    note(&mut referenced, &Some(paste.clip.clone()));
                }
            }
            // A group rollback restores the redo stack it began with.
            for g in self.groups.iter().filter(|g| g.doc == d.uid) {
                for e in &g.redo {
                    for (id, _, _) in &e.object_cuts {
                        referenced.insert(*id);
                    }
                    for paste in &e.object_pastes {
                        note(&mut referenced, &Some(paste.clip.clone()));
                    }
                }
            }
        }
        self.restored_object_cuts.retain(|id| referenced.contains(id));
        // A closed source's mark likewise lives only while something
        // still references the cut it would keep a claim from retaining.
        self.closed_source_cuts.retain(|id| referenced.contains(id));
    }

    /// Refuses a workbook-authored action (a macro step or command button)
    /// replacing the clipboard while it holds another workbook's pending
    /// object cut, or the suspended payload of one whose originals an undo
    /// restored: approving the action never authorised discarding the only
    /// copy of objects already deleted from their workbook, nor the payload
    /// redoing that deletion would need. The cut stays for the person to
    /// paste or replace themselves.
    pub(crate) fn check_authored_clipboard_replace(&self, command: &str) -> Result<()> {
        // Recovery waiting behind the clipboard counts too, and so does a
        // completed paste whose payload now lives only in the destination's
        // record: clearing or copying over the empty clipboard would move
        // the sequence on and invalidate that recovery, although the
        // action owns neither side of the transfer. That holds while the
        // source originals stand restored, and while the destination's
        // insertion is still unsaved — discarding that destination is
        // then the recovery, and an explicit clear since the paste is
        // what would authorise abandoning the payload instead (the
        // person clearing it themselves is that authorisation; a third
        // workbook's macro is not). A destination that already saved
        // the insertion needs no recovery, so it does not block.
        // Owning the source or the destination is enough.
        let history_recovery = self.authored_doc.is_some_and(|authored_doc| {
            let vulnerable = |doc: u64, clip: &ObjectClipboard, inserted: &[model::ObjRef], seq: u64| {
                clip.cut_from.is_some_and(|(source, cut_id)| {
                    source != authored_doc
                        && doc != authored_doc
                        && (self.restored_object_cuts.contains(&cut_id)
                            || (self.clipboard_cleared_seq <= seq
                                && !self.saved_destination_claims.iter().any(|c| c.exported && c.clip.cut_from.is_some_and(|(_, id)| id == cut_id))
                                && self.docs.iter().find(|d| d.uid == doc).is_some_and(|dest| {
                                    let holds = |wb: &Workbook| inserted.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o)));
                                    holds(&dest.wb) && !holds(&dest.saved)
                                })))
                })
            };
            self.transfer_pastes.iter().any(|t| vulnerable(t.doc, &t.clip, &t.inserted, t.seq))
                || self.docs.iter().any(|d| {
                    d.undo
                        .iter()
                        .chain(&d.redo)
                        .any(|e| e.object_pastes.iter().any(|paste| vulnerable(d.uid, &paste.clip, &paste.inserted, paste.ord)))
                })
        });
        if let Some(authored_doc) = self.authored_doc
            && (history_recovery
                || [self.object_clipboard.as_ref(), self.undone_object_cut.as_ref()]
                    .into_iter()
                    .flatten()
                    .chain(self.recovered_object_cuts.iter())
                    .any(|c| c.cut_from.is_some_and(|(source, _)| source != authored_doc)))
        {
            return Err(EngineError::Other(format!(
                "{command} can't replace the clipboard while it holds objects cut from another workbook; paste or replace them first"
            )));
        }
        Ok(())
    }

    /// Logs a clipboard change made outside a command (a front end clearing it,
    /// say), when the log does not already end at the current state. `owner` is
    /// who the caller takes it to be: nobody between commands, or the group on
    /// the active document at a rollback.
    fn log_direct_clipboard_change(&mut self, owner: Option<(u64, u64)>) {
        if self.groups.is_empty() {
            return;
        }
        let logged = self.clipboard_log.last().is_some_and(|c| c.seq == self.clipboard_seq && c.ids == self.clipboard_ids());
        if !logged {
            self.push_clipboard_log(owner);
        }
    }

    /// The next clipboard-copy identity.
    pub(crate) fn next_clipboard_id(&mut self) -> u64 {
        self.next_clipboard_id = self.next_clipboard_id.saturating_add(1);
        self.next_clipboard_id
    }

    /// Whether some document's redo step pasted the cut `cut_id`, so recreating it
    /// by redo is still possible and its spent state must be remembered.
    pub(crate) fn redo_references_cut(&self, cut_id: u64) -> bool {
        self.docs.iter().any(|d| d.redo.iter().any(|e| e.object_pastes.iter().any(|p| p.clip.cut_from.is_some_and(|(_, id)| id == cut_id))))
    }

    /// Remembers that the cut `cut_id` is spent (or its originals restored) while a
    /// redo step elsewhere could still recreate it; see
    /// [`Session::spent_object_cuts`].
    pub(crate) fn mark_cut_spent(&mut self, cut_id: u64) {
        if self.redo_references_cut(cut_id) {
            self.spent_object_cuts.insert(cut_id);
        }
    }

    /// Preserves `clip` as the suspended cut when its source deletion still
    /// has a redo step: the originals are back, so it must not paste, but
    /// redoing that deletion makes it pending again instead of losing the
    /// only payload. A different suspended cut already held keeps its place.
    pub(crate) fn suspend_restored_cut(&mut self, clip: ObjectClipboard) {
        let Some((doc, id)) = clip.cut_from else { return };
        let redoable = self.docs.iter().any(|d| d.uid == doc && d.redo.iter().any(|e| e.object_cuts.iter().any(|(cut, _, _)| *cut == id)));
        let slot_free = self.undone_object_cut.as_ref().and_then(|c| c.cut_from).is_none_or(|(_, held)| held == id);
        if redoable && slot_free {
            self.undone_object_cut = Some(clip);
        }
    }

    /// The clipboard was replaced outside the copy commands (a front end publishing
    /// other text, say): transfers recorded before it no longer stand as they left
    /// the clipboard, and a suspended cut goes with the copy it replaced.
    pub fn note_clipboard_replaced(&mut self) {
        self.clipboard_seq = self.clipboard_seq.saturating_add(1);
        self.clipboard_cleared_seq = self.clipboard_seq;
        self.undone_object_cut = None;
        self.recovered_object_cuts.clear();
    }

    /// Clears the object clipboard and any suspended cut, as a copy of something
    /// else does. Deferred paste records stay: undoing a paste still re-arms its
    /// cut. The sequence moves only when something was actually cleared, so the
    /// front end forgetting a just-spent cut does not block that re-arming.
    pub fn clear_object_clipboard(&mut self) {
        if self.object_clipboard.is_some() || self.undone_object_cut.is_some() || !self.recovered_object_cuts.is_empty() {
            self.clipboard_seq = self.clipboard_seq.saturating_add(1);
            self.clipboard_cleared_seq = self.clipboard_seq;
        }
        self.object_clipboard = None;
        self.undone_object_cut = None;
        self.recovered_object_cuts.clear();
    }

    /// Ties a pending object cut to the undo step that made it, ties cuts pastes
    /// spent to the steps that pasted them, and drops a suspended cut whose redo
    /// step is gone. `cut_before` is the pending cut's identity before the command
    /// or group that just finished: a cut created inside it binds to that step (the
    /// latest entry on its document), while an older cut keeps the step it has,
    /// even when history trimming has since evicted that step — the originals are
    /// still gone, so the cut stays pending and pasteable. `created_after` is the
    /// last history-step identity before that command or group began: a deferred
    /// paste attaches only to a step created after it, the final entry once nested
    /// steps have collapsed, and is discarded rather than carried to an unrelated
    /// step when no such step committed the insertion. Inside a command or a group
    /// on the destination it waits for that command or group to finish.
    pub(crate) fn sync_object_cut(&mut self, cut_before: Option<u64>, created_after: u64) {
        if let Some((doc, id)) = self.object_clipboard.as_ref().and_then(|c| c.cut_from)
            && cut_before != Some(id)
            && !self.in_group(doc)
            && let Some(d) = self.docs.iter_mut().find(|d| d.uid == doc)
            && !d.undo.iter().any(|e| e.object_cuts.iter().any(|(cut, _, _)| *cut == id))
            && let Some(last) = d.undo.last_mut()
        {
            last.object_cuts.push((id, self.clipboard_seq, self.clipboard_seq));
        }
        if self.depth == 0 {
            // Cuts recorded when they were made attach to the final step even
            // when a paste in the same command or group already consumed the
            // clipboard, and even when the step an earlier sync tied them to
            // was collapsed away by an outer command: the record, not the
            // clipboard, is what carries the event. A cut already tied to a
            // surviving undo or redo step needs no second event.
            let mut waiting_cuts = Vec::new();
            for pending in std::mem::take(&mut self.pending_cut_records) {
                if self.in_group(pending.doc) {
                    waiting_cuts.push(pending);
                    continue;
                }
                let tied = self.docs.iter().any(|d| d.undo.iter().chain(&d.redo).any(|e| e.object_cuts.iter().any(|(cut, _, _)| *cut == pending.id)));
                if !tied
                    && let Some(d) = self.docs.iter_mut().find(|d| d.uid == pending.doc)
                    && let Some(last) = d.undo.last_mut().filter(|e| e.id > created_after)
                {
                    last.object_cuts.push((pending.id, pending.seq, pending.seq));
                }
            }
            self.pending_cut_records = waiting_cuts;
            let mut waiting = Vec::new();
            for pending in std::mem::take(&mut self.pending_paste_cuts) {
                if self.in_group(pending.doc) {
                    waiting.push(pending);
                    continue;
                }
                // Attach to the destination's latest step only when this command or
                // group created it; otherwise the insertion was rolled back or
                // undone within the same frame and the record is discarded, never
                // left for an unrelated step to carry out.
                if let Some(d) = self.docs.iter_mut().find(|d| d.uid == pending.doc)
                    && let Some(last) = d.undo.last_mut().filter(|e| e.id > created_after)
                {
                    last.object_pastes.push(ObjectPaste { clip: pending.clip, inserted: pending.inserted, seq: pending.seq, ord: pending.seq });
                }
            }
            self.pending_paste_cuts = waiting;
        }
        // A suspended cut lives only while its step is on the redo stack: a new edit that
        // discarded that branch (or closing the document) drops it, so a later Redo of
        // unrelated edits cannot revive it and paste duplicates.
        if let Some((doc, id)) = self.undone_object_cut.as_ref().and_then(|c| c.cut_from)
            && !self.docs.iter().any(|d| d.uid == doc && d.redo.iter().any(|e| e.object_cuts.iter().any(|(cut, _, _)| *cut == id)))
        {
            self.undone_object_cut = None;
        }
        // Registry entries resolve once the inserted objects stand in
        // neither the destination's current nor its saved workbook (the
        // paste was undone and that removal saved, or rolled back), or
        // the destination is gone; until then closing it must still find
        // the transfer, however far its history has trimmed.
        let docs = &self.docs;
        self.transfer_pastes.retain(|t| {
            docs.iter().find(|d| d.uid == t.doc).is_some_and(|d| {
                let holds = |wb: &model::Workbook| t.inserted.iter().any(|o| wb.sheets.iter().any(|sh| sh.has_object(*o)));
                // A redo step can still recreate the insertion: keep the
                // record while it can, or redoing, saving and undoing again
                // would leave no claim for the saved-destination guard.
                let redoable =
                    d.redo.iter().any(|e| e.object_pastes.iter().any(|paste| paste.clip.cut_from == t.clip.cut_from && paste.inserted == t.inserted));
                holds(&d.wb) || holds(&d.saved) || redoable
            })
        });
        self.promote_recovered_cut();
        self.prune_restored_object_cuts();
    }

    /// The next object-cut identity.
    pub(crate) fn next_object_cut_id(&mut self) -> u64 {
        self.next_object_cut = self.next_object_cut.saturating_add(1);
        self.next_object_cut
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
                if let Err(rollback) = self.group_rollback(token) {
                    log::debug!("group rollback after a failed command: {rollback}");
                }
                Err(e)
            }
            Err(panic) => {
                if let Err(rollback) = self.group_rollback(token) {
                    log::debug!("group rollback after a panic: {rollback}");
                }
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
            clipboard: self.clipboard.clone(),
            object_clipboard: self.object_clipboard.clone(),
            undone_object_cut: self.undone_object_cut.clone(),
            clipboard_ids: self.clipboard_ids(),
            clipboard_owner: self.clipboard_owner,
            recovered_object_cuts: self.recovered_object_cuts.clone(),
            clipboard_cleared_seq: self.clipboard_cleared_seq,
            clipboard_seq: self.clipboard_seq,
            history_id: history_id_now(),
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
        self.last_ended_group = Some((g.id, g.doc));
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
        let cut_before = g.object_clipboard.as_ref().and_then(|c| c.cut_from).map(|(_, id)| id);
        // `d` borrow ends above; tie a cut made inside the group to the group's step.
        // Inside a command the paste records wait for its final entry instead.
        self.sync_object_cut(cut_before, g.history_id);
        if self.groups.is_empty() {
            self.clipboard_log.clear();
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
            if self.groups.iter().any(|g| g.id == id)
                && let Err(e) = self.group_rollback(GroupToken { id, doc })
            {
                log::debug!("group {id} rollback: {e}");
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
    /// were when it began, while retaining the current formula region and save point.
    pub fn group_rollback(&mut self, token: GroupToken) -> Result<()> {
        let g = self.take_group(&token)?;
        let region = self.region();
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == g.doc) else { return Ok(()) };
        let restored = !Arc::ptr_eq(&d.wb, &g.wb);
        if restored {
            d.wb = g.wb;
        }
        d.selection = g.selection;
        d.undo.truncate(g.start);
        d.redo = g.redo;
        let before = d.wb.clone();
        let region_changed = *d.wb.region != *region;
        d.apply_region(region);
        Self::rebind_region_snapshots(&mut self.groups, &mut self.group_step, &mut self.region_frames, d.uid, &before, &d.wb);
        // Region recalculation already rebuilds; an unchanged snapshot needs no graph work.
        if restored && !region_changed {
            #[cfg(test)]
            GROUP_ROLLBACK_REBUILDS.with(|count| count.set(count.get() + 1));
            d.calc.rebuild(&d.wb);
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
        self.last_ended_group = Some((g.id, g.doc));
        // A clipboard change nobody noted (made directly, not through a command) while
        // this group was open on the active document is the group's; on another
        // document it is independent.
        if self.clipboard_ids() != self.clipboard_seen {
            let owner = (self.active().map(|d| d.uid) == Some(g.doc)).then_some((g.id, g.doc));
            self.note_clipboard_change(owner);
            self.log_direct_clipboard_change(owner);
        } else {
            // A sequence-only direct change (the clipboard replaced while empty).
            let owner = (self.active().map(|d| d.uid) == Some(g.doc)).then_some((g.id, g.doc));
            self.log_direct_clipboard_change(owner);
        }
        // The clipboard goes back to the last state that was not the group's own
        // doing — cells, objects, a suspended cut and the sequence together: a
        // cut made inside is rolled back with its edits (the originals are
        // back, so it must not paste duplicates), and a cut from before that
        // the group spent is pending again. A copy made independently in
        // another workbook while the group was open (the debugger paused, say)
        // is not the group's to undo and stays, even when the group changed
        // the clipboard again after it. Restoring the sequence with the state
        // keeps a paste made before the group standing as it left the
        // clipboard, so undoing it still re-arms its cut.
        let independent = self
            .clipboard_log
            .iter()
            .rev()
            .find(|c| c.seq > g.clipboard_seq && !c.owner.is_some_and(|(id, doc)| doc == g.doc && id >= g.id))
            .cloned();
        match independent {
            Some(change) => {
                self.clipboard = change.clipboard;
                self.object_clipboard = change.object_clipboard;
                self.undone_object_cut = change.undone_object_cut;
                self.recovered_object_cuts = change.recovered_object_cuts;
                self.clipboard_cleared_seq = change.clipboard_cleared_seq;
                self.clipboard_seen = change.ids;
                self.clipboard_owner = change.owner;
                self.clipboard_seq = change.seq;
                self.clipboard_log.retain(|c| c.seq <= change.seq);
            }
            None => {
                self.clipboard = g.clipboard;
                self.object_clipboard = g.object_clipboard;
                self.undone_object_cut = g.undone_object_cut;
                self.recovered_object_cuts = g.recovered_object_cuts;
                self.clipboard_cleared_seq = g.clipboard_cleared_seq;
                self.clipboard_seen = g.clipboard_ids;
                self.clipboard_owner = g.clipboard_owner;
                self.clipboard_seq = g.clipboard_seq;
                self.clipboard_log.retain(|c| c.seq <= g.clipboard_seq);
            }
        }
        // Deferred paste records the group created go with its insertion: left
        // behind, the next command would tie the rolled-back paste to an unrelated
        // step, whose redo would then spend the restored cut without inserting
        // anything. Records from independent work in another workbook stay.
        let mut discarded = Vec::new();
        self.pending_paste_cuts.retain(|pending| {
            let owned = pending.groups.contains(&g.id);
            if owned {
                discarded.push(pending.clip.clone());
            }
            !owned
        });
        // Cut records the group created go with the removal they recorded: the
        // originals are back, and no step will carry the event. Remember them
        // as restored, so another group's rollback restoring a snapshot of
        // the cut cannot revive it beside those originals.
        for pending in self.pending_cut_records.iter().filter(|pending| pending.groups.contains(&g.id)) {
            self.restored_object_cuts.insert(pending.id);
        }
        self.pending_cut_records.retain(|pending| !pending.groups.contains(&g.id));
        // A logged clipboard restored above may hold a cut whose source undo
        // (or an earlier rollback) already restored the originals while the
        // clipboard stood empty, so no newer state was logged: that cut is
        // not pending any more, whatever the snapshot says.
        if let Some((_, cut_id)) = self.object_clipboard.as_ref().and_then(|c| c.cut_from)
            && self.restored_object_cuts.contains(&cut_id)
            && let Some(clip) = self.object_clipboard.take()
        {
            // Not pending while the originals stand, but a redoable source
            // deletion still needs its payload: suspend it rather than
            // discarding the only copy.
            self.suspend_restored_cut(clip);
        }
        for clip in discarded {
            if let Some((_, cut_id)) = clip.cut_from {
                // The insertion is gone, so no destination holds this cut.
                self.committed_object_cuts.remove(&cut_id);
                if self.object_clipboard.as_ref().is_some_and(|c| c.id == clip.id) {
                    // The rollback made the cut pending again: it is not spent.
                    self.spent_object_cuts.remove(&cut_id);
                } else {
                    // The insertion is gone and the cut is not pending (its
                    // originals are back, or an independent copy replaced it): a
                    // redo step elsewhere must not recreate it.
                    self.mark_cut_spent(cut_id);
                }
            }
        }
        // A cut the rollback made pending again is not spent, however it was spent
        // inside the group.
        if let Some((_, cut_id)) = self.object_clipboard.as_ref().and_then(|c| c.cut_from) {
            self.spent_object_cuts.remove(&cut_id);
            self.committed_object_cuts.remove(&cut_id);
        }
        if self.groups.is_empty() {
            self.clipboard_log.clear();
        } else {
            // The state this rollback exposed may be one coalescing dropped
            // from the log (a newer state another group needed superseded
            // it): log it again, so a later rollback of a group still open
            // finds the independent state instead of its own starting one.
            let logged = self.clipboard_log.last().is_some_and(|c| c.seq == self.clipboard_seq && c.ids == self.clipboard_ids());
            if !logged {
                let owner = self.clipboard_owner;
                self.push_clipboard_log(owner);
            }
        }
        self.prune_restored_object_cuts();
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

    /// The undo groups open on the document with this uid, outermost first.
    pub(crate) fn groups_on(&self, doc: u64) -> Vec<u64> {
        self.groups.iter().filter(|g| g.doc == doc).map(|g| g.id).collect()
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
        let file_dialog = |name: &str| matches!(name, "open" | "saveAs" | "getData");
        let asked_for_file = requests.iter().any(|q| matches!(q, UiRequest::Dialog(name, _) if file_dialog(name.as_str())));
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

// Observe real rollback rebuild calls without adding production state or timing assertions.
#[cfg(test)]
thread_local! { static GROUP_ROLLBACK_REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod tests;
