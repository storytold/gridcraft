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

use std::sync::Arc;

use gridcraft_calc::Calc;
use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::Workbook;
use serde::Serialize;
use serde_json::{Value as Json, json};

pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command, register_test_command};
pub use gridcraft_calc as calc;
pub use gridcraft_core as core;
pub use gridcraft_formula as formula;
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

/// What `finish_journal` needs to know about the command that just ran.
struct JournalFlags {
    consumes_clipboard: bool,
    paste_uses_discarded_clipboard: bool,
    changed: bool,
    history_before: bool,
}

/// The document's dependency bookkeeping before an edit: what an undo restores.
#[derive(Clone, Debug, Default)]
pub struct HistoryDeps {
    /// The document's inherited paste dependencies.
    pub derived_groups: Vec<u64>,
    /// Whether the document's history held a non-replayable step.
    pub history_unsafe: bool,
}

/// Numbers each undo/redo history entry, so a journal record can name the entries it created and
/// consumed.
static NEXT_HISTORY_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn fresh_history_id() -> u64 {
    NEXT_HISTORY_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The undo group opened by [`Session::group_begin`].
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// Unique id of this entry, named by the journal record that created it.
    pub id: u64,
    pub label: String,
    pub wb: Arc<Workbook>,
    pub selection: Selection,
    /// Estimate of storage this snapshot retains beyond the next workbook version.
    pub retained_bytes: usize,
    /// The document's dependency bookkeeping before this edit: undoing it restores them.
    pub deps: HistoryDeps,
    /// Whether replaying the journal applies this edit's change (its own record or replayable
    /// nested records carry it). Undoing it while the journal's Undo record is skipped leaves
    /// replay with the change while the live workbook drops it.
    pub replay_applied: bool,
}

impl HistoryEntry {
    fn new(label: String, wb: Arc<Workbook>, next: &Workbook, selection: Selection, deps: HistoryDeps, replay_applied: bool) -> Self {
        let retained_bytes = history_retained_bytes(&wb, next);
        HistoryEntry { id: fresh_history_id(), label, wb, selection, retained_bytes, deps, replay_applied }
    }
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
    /// The Data Model, its view and metadata, captured the first time a model-state command
    /// runs in this group on the group's own workbook. A group that never does has no rollback
    /// authority over the session-wide model.
    dax: Option<DaxSnapshot>,
    /// The model revision when the group first touched the model, kept even after a redundant
    /// content snapshot was released, so a rollback can still mark the revision sequence divergent.
    dax_revision_start: Option<u64>,
    /// Journal sequence where the group's entries start; while the group is open they are
    /// pending (uncommitted), and a rollback marks them discarded. A sequence survives journal
    /// eviction and clearing, unlike a vector offset.
    journal_start: u64,
    /// Whether an undoable or model command succeeded in this group, even if its journal entry
    /// was later evicted or cleared. Used to mark later file outputs as replay-dependent.
    edited: bool,
    /// Whether an undoable command changed the workbook itself (a model-only edit does not
    /// change what a file export reads).
    workbook_edited: bool,
    /// The redo stack when the group began (a rollback puts it back).
    redo: Vec<HistoryEntry>,
    /// The document's inherited paste dependencies when the group began.
    derived_groups: Vec<u64>,
    /// Whether the document's history held a non-replayable step when the group began: undoing or
    /// rolling back the group restores that state instead of clearing it.
    history_unsafe: bool,
    /// Whether a replayable journal record changed this document while the group was open: an
    /// Undo that replay skips still leaves those edits in the replayed workbook.
    replay_applied: bool,
    /// Enclosing groups' replay flags when this group began: rolling this group back discards the
    /// replayable records it wrote, so their flags return to what they were.
    enclosing_replay: Vec<(u64, bool)>,
    /// The document's replayable-record count when the group began: a rollback discards the
    /// replayable records it wrote, so an enclosing wrapper does not count them.
    replay_seq: u64,
    /// Where the recording was when the group began (`None` when nothing was recording): a
    /// rollback takes back the steps recorded since, as it takes back their edits.
    recorded: Option<(u64, u64)>,
    /// Whether an insertion with `keepClipboard` remapped or re-snapshotted this document's
    /// pending cut while the group was open: rolling back restores the pre-insert workbook, so
    /// the cut is cancelled
    /// instead of naming unrelated cells.
    remapped_cut: bool,
}

/// The session-wide Data Model state an undo group owned before its first model-state command.
#[derive(Clone, Debug)]
struct DaxSnapshot {
    model: Option<gridcraft_dax::DataModel>,
    view: cmd::dax::ModelView,
    metadata: gridcraft_dax::model::ModelMetadata,
    revision: u64,
}

/// The message for a model-state command refused because a group on another workbook owns the
/// shared Data Model.
const MODEL_GROUP_BUSY: &str = "Another workbook has an open undo group that owns the Data Model; finish it first";

/// Commands that publish a file from current workbook state and are not undone by rollback.
fn is_external_output(id: &str) -> bool {
    matches!(id, "file.save" | "file.saveAs" | "file.exportCsv" | "file.exportHtml" | "file.exportPdf" | "file.print")
}

/// JSON parameters as a command sees them: `null` means an empty object.
fn normalized_params(params: Json) -> Json {
    if params.is_null() { Json::Object(Default::default()) } else { params }
}

/// Whether two optional models hold the same state, treating matching NaN cells as equal.
fn same_model_snapshot(snapshot: &Option<gridcraft_dax::DataModel>, current: &Option<gridcraft_dax::DataModel>) -> bool {
    match (snapshot, current) {
        (Some(snapshot), Some(current)) => snapshot.same_model_state(current),
        (None, None) => true,
        _ => false,
    }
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
    /// How many replayable journal records applied a change to this document. A wrapper's history
    /// entry compares it before and after its command: a nested Undo that shrinks the undo stack
    /// below the command's start still counts the replayable records its script applied.
    pub replay_seq: u64,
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
    bytes
}

/// Pushes one step and returns the id of the entry it created.
fn push_history(
    history: &mut Vec<HistoryEntry>,
    label: String,
    wb: Arc<Workbook>,
    next: &Workbook,
    selection: Selection,
    deps: HistoryDeps,
    replay_applied: bool,
) -> u64 {
    let entry = HistoryEntry::new(label, wb, next, selection, deps, replay_applied);
    let id = entry.id;
    push_history_with_budget(history, entry, UNDO_BYTES_LIMIT);
    id
}

fn push_history_with_budget(history: &mut Vec<HistoryEntry>, entry: HistoryEntry, byte_budget: usize) {
    history.push(entry);
    trim_to_budget(history, byte_budget);
}

/// Adds a step without applying the limits: inside a command they wait for the outermost
/// command to collapse its steps (see [`Session::trim_history`]).
/// Pushes one step without applying the limits; returns the id of the entry it created.
fn push_entry(
    history: &mut Vec<HistoryEntry>,
    label: String,
    wb: Arc<Workbook>,
    next: &Workbook,
    selection: Selection,
    deps: HistoryDeps,
    replay_applied: bool,
) -> u64 {
    let entry = HistoryEntry::new(label, wb, next, selection, deps, replay_applied);
    let id = entry.id;
    history.push(entry);
    id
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
            replay_seq: 0,
        }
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
}

/// Width in points of one line of text drawn in a cell font, measured by a front end that has
/// the font the grid draws with. With `exact` false the front end may answer with a cheaper
/// measure that is never narrower (AutoFit asks for it on columns with many distinct values).
/// Commands call it while they run, so a front end must not run commands while holding a lock
/// the measure takes (egui's: see `theme::cell_text_width` in the UI crate).
pub type TextWidth = Arc<dyn Fn(&str, &model::Font, bool) -> f32 + Send + Sync>;

/// The session's command journal: `(command, params)` entries paired with their replay
/// requirements: the external input names their redaction removed (an inline `dataModel.load`'s
/// `json`/`model`), `revision` for an edit whose revision precondition a rollback made
/// unreachable on replay, or `rollback` for a model command the rollback discarded. The
/// requirements travel with their symbols, so the public read view cannot remove one without the
/// other.
/// The history entries a journal record created and consumed, so a rollback that discards a
/// record also discards the Undo/Redo records that consumed the steps it created.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HistoryRefs {
    /// Ids of the undo/redo entries this record created (its own step, or the entries an Undo or
    /// Redo pushed onto the other stack).
    pub produced: Vec<u64>,
    /// Ids of the undo/redo entries an Undo or Redo popped while it ran.
    pub consumed: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Journal {
    entries: Vec<(String, Json)>,
    requires: Vec<Vec<String>>,
    /// Monotonic sequence of each entry, parallel to `entries`. Sequence numbers are not reused
    /// when old entries are evicted or the journal is cleared, so an open group's start survives
    /// both.
    sequences: Vec<u64>,
    docs: Vec<u64>,
    /// For an external file output, the enclosing edited group ids it depended on.
    output_groups: Vec<Vec<u64>>,
    /// For each record, the undo/redo history entries it created or consumed.
    history: Vec<HistoryRefs>,
    next_sequence: u64,
}

impl std::ops::Deref for Journal {
    type Target = Vec<(String, Json)>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl serde::Serialize for Journal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.entries.serialize(serializer)
    }
}

impl Journal {
    fn push(&mut self, entry: (String, Json), requires: Vec<String>, doc: u64) {
        self.entries.push(entry);
        self.requires.push(requires);
        self.sequences.push(self.next_sequence);
        self.docs.push(doc);
        self.output_groups.push(Vec::new());
        self.history.push(HistoryRefs::default());
        self.next_sequence = self.next_sequence.wrapping_add(1);
    }
    fn drain(&mut self, count: usize) {
        let count = count.min(self.entries.len());
        self.entries.drain(..count);
        self.requires.drain(..count.min(self.requires.len()));
        self.sequences.drain(..count.min(self.sequences.len()));
        self.docs.drain(..count.min(self.docs.len()));
        self.output_groups.drain(..count.min(self.output_groups.len()));
        self.history.drain(..count.min(self.history.len()));
    }
    fn truncate(&mut self, keep: usize) {
        self.entries.truncate(keep);
        self.requires.truncate(keep);
        self.sequences.truncate(keep);
        self.docs.truncate(keep);
        self.output_groups.truncate(keep);
        self.history.truncate(keep);
    }
    /// The sequence at `index`, for a group boundary that must survive eviction.
    fn sequence(&self, index: usize) -> Option<u64> {
        self.sequences.get(index).copied()
    }
    fn doc(&self, index: usize) -> Option<u64> {
        self.docs.get(index).copied()
    }
    fn output_groups(&self, index: usize) -> &[u64] {
        self.output_groups.get(index).map(Vec::as_slice).unwrap_or(&[])
    }
    fn history(&self, index: usize) -> Option<&HistoryRefs> {
        self.history.get(index)
    }
    /// Records the history entries an Undo/Redo command consumed and produced on the entry it
    /// just pushed.
    fn set_last_history(&mut self, consumed: Vec<u64>, produced: Vec<u64>) {
        if let Some(last) = self.history.last_mut() {
            last.consumed.extend(consumed);
            last.produced.extend(produced);
        }
    }
    /// Notes the undo/redo entry a command's own record created.
    fn add_last_produced(&mut self, id: u64) {
        if let Some(last) = self.history.last_mut()
            && !last.produced.contains(&id)
        {
            last.produced.push(id);
        }
    }
    /// Stores `groups` on the last entry and returns the storage they retain, so the journal's
    /// byte budget counts the dependency vectors as well as `(id, params)`.
    fn mark_last_output_groups(&mut self, groups: Vec<u64>) -> usize {
        let bytes = groups.capacity().saturating_mul(std::mem::size_of::<u64>());
        if let Some(last) = self.output_groups.last_mut() {
            *last = groups;
            bytes
        } else {
            0
        }
    }
    /// Storage retained by the output-group vector of entry `index`.
    fn output_storage(&self, index: usize) -> usize {
        self.output_groups.get(index).map_or(0, |groups| groups.capacity().saturating_mul(std::mem::size_of::<u64>()))
    }
    /// The sequence the next pushed entry will carry.
    fn next_sequence(&self) -> u64 {
        self.next_sequence
    }
    /// Adds a replay requirement to an existing entry without removing it from the audit log.
    fn add_requirement(&mut self, index: usize, requirement: &str) {
        if let Some(requires) = self.requires.get_mut(index)
            && !requires.iter().any(|existing| existing == requirement)
        {
            requires.push(requirement.to_string());
        }
    }
    /// Clears the journal and its audit metadata together. The sequence counter keeps going, so
    /// an open group boundary still separates entries recorded after the clear.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.requires.clear();
        self.sequences.clear();
        self.docs.clear();
        self.output_groups.clear();
        self.history.clear();
    }
}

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
    /// Edited group ids whose state the copy or cut that filled `clipboard` captured.
    clipboard_groups: Vec<u64>,
    /// Whether a rollback discarded edits captured by the current clipboard.
    clipboard_discarded: bool,
    /// Replay requirements of the copy or cut record that filled the clipboard: a paste consuming
    /// that clipboard reuses its source and inherits every requirement.
    clipboard_requires: Vec<String>,
    /// The document whose pending cut was cancelled while the running command runs (a rollback
    /// or an Undo/Redo replaced the workbook that named it). A failed compound command can put the
    /// clipboard back, so the journal records the cancellation only once the outermost command
    /// has settled (see [`Session::flush_cut_cancellation`]).
    cut_cancelled: Option<u64>,
    /// Replay requirements carried onto every journal record a compound command's nested steps
    /// write: Insert Copied Cells' insertion, paste and source deletion share one replay unit.
    carried_journal_requires: Vec<String>,
    /// The clipboard's source groups carried onto those same nested records, as the paste itself
    /// carries them: while a source group is open they stay pending, and its rollback discards
    /// the insertion with the paste.
    carried_journal_groups: Vec<u64>,
    /// Per document, group ids whose state arrived through pasted content.
    derived_groups: std::collections::BTreeMap<u64, Vec<u64>>,
    /// Group ids that have already rolled back (ids are never reused).
    rolled_back_groups: std::collections::BTreeSet<u64>,
    /// Documents whose undo history contains a command whose journal record is not replayable.
    history_unsafe: std::collections::BTreeSet<u64>,
    /// Documents whose live workbook has lost changes the replayed one still holds: a skipped Undo
    /// removed edits replay had applied, so the two diverge from there on. The divergence outlives
    /// the Undo that caused it, so a later Undo must not clear the document's unsafe history.
    history_diverged: std::collections::BTreeSet<u64>,
    /// The undo/redo entries the running command consumed and created: an Undo or Redo fills it,
    /// and `execute` attaches it to the record it journals.
    pending_history: HistoryRefs,
    pub prefs: Prefs,
    pub mode: Mode,
    /// Commands run so far, without their passwords ([`cmd::journal_params`]); each entry keeps
    /// the external input its redaction removed next to it ([`Journal`]).
    pub journal: Journal,
    /// Serialized size of each journal entry, measured once when it is pushed, and their sum.
    journal_sizes: Vec<usize>,
    journal_bytes: usize,
    /// Whether an observable model rollback moved `dax_revision` past the sequence a straight
    /// journal replay would produce; revision-guarded edits recorded after it are audit-only.
    journal_revisions_diverged: bool,
    /// During a `control.press` whose nested commands are journaled, the depth of that wrapper,
    /// so its own record is marked audit-only rather than replaying the nested effects twice.
    wrapper_journal_depth: Option<u32>,
    /// While a dry run runs (the footprint, `macro.check`), its commands are not journaled: the
    /// dry run is put back, and journaling it would evict the person's own oldest entries.
    pub(crate) journal_paused: u32,
    pub ui_requests: Vec<UiRequest>,
    /// Format painter source style (sticky when double-clicked).
    pub format_painter: Option<(Arc<Workbook>, usize, RangeRef, bool)>,
    /// Edited group ids whose state the format-painter pickup captured; a rollback of one of them
    /// makes the stored painter's snapshot discarded, like a copied clipboard.
    format_painter_groups: Vec<u64>,
    /// Whether a rollback discarded the edits the stored format painter captured.
    format_painter_discarded: bool,
    /// Replay requirements of the pickup record that filled the format painter; an apply record
    /// propagates them like a paste propagates its copy's requirements.
    format_painter_requires: Vec<String>,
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
    /// Data Model loaded from a JSON model file (Power Pivot prototype). Application state, not
    /// saved in the workbook.
    pub dax_model: Option<gridcraft_dax::DataModel>,
    /// Power Pivot window view state: the Data View's sorts, per-column filters and the Show
    /// Hidden / Show Implicit Measures toggles. Application state, not workbook data; the derived
    /// `Default` starts it empty and `dataModel.load` resets it.
    pub dax_view: cmd::dax::ModelView,
    /// The model metadata read from the model JSON (hidden columns, date tables, default
    /// summarization). Metadata, not view state: it belongs to the model document and travels in
    /// it, but the session holds it because `dax_model` does.
    pub dax_metadata: gridcraft_dax::model::ModelMetadata,
    /// Counts every change to the model document (rows, formulas, metadata); view state does
    /// not bump it. `dataModel.status` reports it as `revision` for edit preconditions.
    pub dax_revision: u64,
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
            // An open group on the closed workbook goes without a rollback (its token went with
            // the workbook), so resolve the session-wide Data Model state it owns first. The run
            // did not end with Keep, so the snapshot the outermost group took comes back instead
            // of leaving partial model edits behind in the session; a group that never ran a
            // model-state command owns nothing and leaves another workbook's model edits alone.
            let journal_start = self.groups.iter().filter(|g| g.doc == d.uid).map(|g| g.journal_start).min();
            let model_revision_start = self.groups.iter().filter(|g| g.doc == d.uid).filter_map(|g| g.dax_revision_start).min();
            let live_revision = self.dax_revision;
            let restoring = self.groups.iter().filter(|g| g.doc == d.uid && g.dax.is_some()).min_by_key(|g| g.id).and_then(|g| g.dax.clone());
            let mut diverged = false;
            if let Some(snapshot) = restoring {
                self.dax_model = snapshot.model;
                self.dax_view = snapshot.view;
                self.dax_metadata = snapshot.metadata;
                // Restoring observable model state must never hand out a revision number that was
                // already observed: a delayed `dataModel.updateMeasure` could otherwise match a
                // replacement model. An unobservable `macro.check` preview restores its exact
                // revision separately in `macros::run::Saved`.
                if live_revision != snapshot.revision {
                    self.dax_revision = self.dax_revision.wrapping_add(1);
                    diverged = true;
                }
            }
            if model_revision_start.is_some_and(|start| live_revision != start) {
                diverged = true;
            }
            if diverged {
                self.journal_revisions_diverged = true;
                if let Some(start) = journal_start {
                    self.mark_revision_guarded_since(start);
                }
            }
            let closed_groups: Vec<u64> = self.groups.iter().filter(|g| g.doc == d.uid).map(|g| g.id).collect();
            if let Some(start) = journal_start {
                self.mark_rolled_back_journal(start, d.uid, &closed_groups);
            }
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

    /// Whether this paste consumes the live clipboard rather than external text.
    fn paste_consumes_clipboard(&self, id: &str, params: &Json) -> bool {
        if self.clipboard.is_none() {
            return false;
        }
        match id {
            "edit.paste" => match params.get("text").and_then(Json::as_str) {
                Some(text) => {
                    self.clipboard.as_ref().is_some_and(|clip| clip.text.trim_end_matches(['\r', '\n']) == text.trim_end_matches(['\r', '\n']))
                }
                None => true,
            },
            "edit.pasteSpecial" => true,
            _ => false,
        }
    }

    /// Records a command in the macro recording buffer, when one is running.
    fn record_command(
        &mut self,
        id: &str,
        params: &Json,
        result: &Result<Json>,
        place: Option<(u64, usize, String, Selection)>,
        opened_dialog: bool,
        changed: bool,
    ) {
        let Some((doc, sheet, sheet_name, selection)) = place.filter(|_| (!opened_dialog || changed) && !record::NOT_RECORDED.contains(&id)) else {
            return;
        };
        let Some(rec) = self.recorder.as_mut() else { return };
        // A toggle (Bold) is recorded with the state it set, as Excel records
        // `Bold = True`: playing it back sets that state rather than flipping it again.
        let recorded = if id == "dataModel.load" {
            Json::Object(Default::default())
        } else {
            match result {
                Ok(r) if params.is_object() => record::with_toggle_state(id, cmd::journal_params(params), r),
                _ => cmd::journal_params(params),
            }
        };
        let kept = rec.push(record::RecordedStep { doc, sheet, sheet_name, selection, id: id.to_string(), params: recorded });
        // A script or macro run is kept with the steps it ran, so editing or deleting the
        // script or macro before the recording stops does not change what was recorded.
        if let Some(ran) = self.script_ran.take()
            && kept
            && matches!(id, "automate.runScript" | "macro.run")
        {
            rec.attach_ran(ran);
        }
    }

    /// Journals a successful command and keeps the clipboard provenance in step with it. Returns
    /// whether replaying the journal applies the command's change (its record is replayable).
    fn finish_journal(&mut self, id: &str, params: &Json, doc_uid: Option<u64>, flags: JournalFlags) -> bool {
        let JournalFlags { consumes_clipboard, paste_uses_discarded_clipboard, changed, history_before } = flags;
        let (journal_params, mut requires) = self.journal_entry(id, params);
        for requirement in &self.carried_journal_requires {
            if !requires.iter().any(|r| r == requirement) {
                requires.push(requirement.clone());
            }
        }
        let copy_captured = matches!(id, "edit.copy" | "edit.cut");
        let painter_pickup = id == "edit.formatPainter" && params.get("apply").is_none();
        let painter_apply = id == "edit.formatPainter" && params.get("apply").is_some();
        // A copy or cut with no range reads the selection: a group that moved the selection changed
        // what it captured, so a rollback discards the copy and the pastes that consume it. A null or
        // non-string range/cell falls back to the selection in `target_ranges`, so it counts as omitted.
        let default_range =
            (copy_captured && cmd::str_param(params, "range").is_none() && cmd::str_param(params, "cell").is_none()) || painter_pickup;
        let mut output_groups: Vec<u64> = if consumes_clipboard {
            self.clipboard_groups.clone()
        } else if copy_captured || is_external_output(id) || id == "range.move" || painter_pickup {
            let groups: Vec<u64> = doc_uid
                .map(|doc| {
                    let mut groups: Vec<u64> = self.derived_groups.get(&doc).cloned().unwrap_or_default();
                    groups.extend(self.groups.iter().filter(|group| group.doc == doc && group.workbook_edited).map(|group| group.id));
                    if default_range && let Some(d) = self.docs.iter().find(|d| d.uid == doc) {
                        groups.extend(self.groups.iter().filter(|group| group.doc == doc && group.selection != d.selection).map(|group| group.id));
                    }
                    groups.sort_unstable();
                    groups.dedup();
                    groups
                })
                .unwrap_or_default();
            groups
        } else {
            Vec::new()
        };
        // A command that changed this document may have read worksheet state inherited from a
        // discarded paste (Fill Right, arithmetic Paste Special, ...), so carry the document's
        // inherited dependencies on every changed command.
        if changed && let Some(doc) = doc_uid {
            output_groups.extend(self.derived_groups.get(&doc).into_iter().flatten().copied());
            output_groups.sort_unstable();
            output_groups.dedup();
        }
        // A compound paste's nested records depend on the copy's source groups as the paste
        // does: while a source group is open they stay pending, and its rollback discards them.
        for group in &self.carried_journal_groups {
            if !output_groups.contains(group) {
                output_groups.push(*group);
            }
        }
        // A format-painter pickup is undoable, so any group open when it ran has its record marked
        // by that group's rollback; remember every open group so the stored painter's provenance
        // is discarded with it and a later apply record inherits the requirement.
        if painter_pickup && let Some(doc) = doc_uid {
            output_groups.extend(self.groups.iter().filter(|group| group.doc == doc).map(|group| group.id));
            output_groups.sort_unstable();
            output_groups.dedup();
        }
        // An apply reads the pickup's source snapshot: the groups the pickup depended on travel with
        // the apply record, so a rollback of one discards the apply too and later edits on the
        // destination inherit the dependency.
        if painter_apply && !self.format_painter_groups.is_empty() {
            output_groups.extend(self.format_painter_groups.iter().copied());
            output_groups.sort_unstable();
            output_groups.dedup();
        }
        // An Undo that consumes a non-replayable history entry is itself not replayable.
        if matches!(id, "edit.undo" | "edit.redo") && history_before && !requires.iter().any(|r| r == "history") {
            requires.push("history".to_string());
        }
        // A document whose history holds a non-replayable step (an audit-only Undo) cannot
        // produce a replayable export either: the replayed file would hold the pre-undo value.
        if let Some(doc) = doc_uid
            && self.history_unsafe.contains(&doc)
            && (is_external_output(id) || matches!(id, "edit.copy" | "edit.cut" | "range.move"))
            && !requires.iter().any(|r| r == "history")
        {
            requires.push("history".to_string());
        }
        let inherited_rolled_back = output_groups.iter().any(|id| self.rolled_back_groups.contains(id));
        if (paste_uses_discarded_clipboard || inherited_rolled_back) && !requires.iter().any(|r| r == "discarded") {
            requires.push("discarded".to_string());
        }
        // A paste reuses the clipboard its copy filled: when that copy could not be replayed, the
        // paste's input comes from the same skipped source and is audit-only too.
        if consumes_clipboard {
            for requirement in &self.clipboard_requires {
                if !requires.iter().any(|r| r == requirement) {
                    requires.push(requirement.clone());
                }
            }
        }
        self.propagate_painter_requirements(painter_apply, &mut requires);
        if copy_captured {
            // The live clipboard keeps its source groups even if this journal entry is later
            // cleared or evicted; a rollback checks them directly.
            self.clipboard_groups = output_groups.clone();
            self.clipboard_discarded = inherited_rolled_back;
            self.clipboard_requires = requires.clone();
            // A replayable copy or cut refills the clipboard on replay as it did live, so a cut
            // cancelled earlier in this command needs no clear record. An audit-only one is skipped
            // by replay, which would keep the cancelled cut: the record stays pending.
            if requires.is_empty() {
                self.cut_cancelled = None;
            }
        }
        self.capture_painter_provenance(painter_pickup, &output_groups, &requires);
        if !requires.is_empty()
            && changed
            && crate::find_command(id).is_some_and(|spec| spec.undoable)
            && let Some(doc) = doc_uid
        {
            self.history_unsafe.insert(doc);
        }
        let replay_applied = changed && requires.is_empty();
        if replay_applied && let Some(doc) = doc_uid {
            for group in self.groups.iter_mut().filter(|group| group.doc == doc) {
                group.replay_applied = true;
            }
            if let Some(d) = self.docs.iter_mut().find(|d| d.uid == doc) {
                d.replay_seq = d.replay_seq.saturating_add(1);
            }
        }
        self.push_journal(id, journal_params, requires, doc_uid.unwrap_or(0), output_groups);
        if consumes_clipboard
            && !self.clipboard_groups.is_empty()
            && let Some(doc) = doc_uid
        {
            let derived = self.derived_groups.entry(doc).or_default();
            derived.extend(self.clipboard_groups.iter().copied());
            derived.sort_unstable();
            derived.dedup();
        }
        if painter_apply
            && !self.format_painter_groups.is_empty()
            && let Some(doc) = doc_uid
        {
            let derived = self.derived_groups.entry(doc).or_default();
            derived.extend(self.format_painter_groups.iter().copied());
            derived.sort_unstable();
            derived.dedup();
        }
        if self.clipboard.is_none() {
            self.clipboard_groups.clear();
            self.clipboard_discarded = false;
            self.clipboard_requires.clear();
        }
        if self.format_painter.is_none() {
            self.format_painter_groups.clear();
            self.format_painter_discarded = false;
            self.format_painter_requires.clear();
        }
        recent::note(&mut self.prefs.recent_functions, id, params);
        replay_applied
    }

    /// A format-painter apply record inherits the pickup's replay requirements and is audit-only
    /// when a rollback discarded the source snapshot the painter still holds.
    fn propagate_painter_requirements(&self, painter_apply: bool, requires: &mut Vec<String>) {
        if !painter_apply {
            return;
        }
        for requirement in &self.format_painter_requires {
            if !requires.iter().any(|r| r == requirement) {
                requires.push(requirement.clone());
            }
        }
        if self.format_painter_discarded && !requires.iter().any(|r| r == "discarded") {
            requires.push("discarded".to_string());
        }
    }

    /// Remembers the provenance of a format-painter pickup so a later apply can carry it.
    fn capture_painter_provenance(&mut self, painter_pickup: bool, output_groups: &[u64], requires: &[String]) {
        if !painter_pickup {
            return;
        }
        self.format_painter_groups = output_groups.to_vec();
        self.format_painter_discarded = false;
        self.format_painter_requires = requires.to_vec();
    }

    /// The journaled parameters and audit requirements for a successful command.
    fn journal_entry(&self, id: &str, params: &Json) -> (Json, Vec<String>) {
        let (journal_params, mut requires) = if id == "dataModel.load" {
            let mut redacted = cmd::journal_params(params);
            let mut requires = Vec::new();
            if let Some(entry) = redacted.as_object_mut() {
                for key in ["json", "model"] {
                    if entry.remove(key).is_some() {
                        requires.push(key.to_string());
                    }
                }
            }
            (redacted, requires)
        } else {
            (cmd::journal_params(params), Vec::new())
        };
        // A revision-guarded edit after an observable rollback cannot be replayed: the rollback
        // bump has no journal entry, so the recorded revision is unreachable.
        if self.journal_revisions_diverged && params.get("revision").is_some_and(|value| !value.is_null()) {
            requires.push("revision".to_string());
        }
        // A debugger action controls an interactive run; replaying it would pause the debugger
        // and lock the workbook for the step records that follow. Macro and control wrappers
        // duplicate their nested records, which are the single executable representation.
        if id == "macro.debug" {
            requires.push("debugger".to_string());
        } else if matches!(id, "macro.run" | "automate.runScript") {
            requires.push("macro".to_string());
        } else if id == "home.insertCopiedCells" {
            requires.push("wrapper".to_string());
        } else if id == "control.press" && self.wrapper_journal_depth == Some(self.depth + 1) {
            requires.push("control".to_string());
        }
        if matches!(id, "edit.undo" | "edit.redo") && self.active().is_some_and(|d| self.history_unsafe.contains(&d.uid)) {
            requires.push("history".to_string());
        }
        (journal_params, requires)
    }

    /// Journals a command, then trims the oldest entries past either cap. A recording in progress
    /// keeps pointing at the same entry (the steps the trim dropped are lost).
    fn push_journal(&mut self, id: &str, params: Json, requires: Vec<String>, doc: u64, output_groups: Vec<u64>) {
        // Counted as it is written, without building the text: a paste's params can be MBs.
        let size = |e: &(String, Json)| {
            let mut counter = ByteCounter(0);
            serde_json::to_writer(&mut counter, e).map_or(0, |()| counter.0)
        };
        if self.journal_sizes.len() != self.journal.len() {
            self.journal_sizes =
                self.journal.iter().enumerate().map(|(index, entry)| size(entry).saturating_add(self.journal.output_storage(index))).collect();
            self.journal_bytes = self.journal_sizes.iter().sum();
        }
        let entry = (id.to_string(), params);
        let mut entry_size = size(&entry);
        self.journal.push(entry, requires, doc);
        if !output_groups.is_empty() {
            entry_size = entry_size.saturating_add(self.journal.mark_last_output_groups(output_groups));
        }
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
            self.journal.drain(n);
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

    /// The journal as `engine.journal` readers see it: each entry carries `replayable`, and an
    /// entry whose payload or precondition replay cannot reconstruct carries `requires`, the
    /// external input that must be supplied again to re-run it. An inline `dataModel.load` is an
    /// audit entry (`replayable: false`, `requires: ["json"]` or `["model"]`); a path load stays
    /// replayable. A model-state command discarded by an undo-group rollback is an audit entry
    /// with `requires: ["rollback"]` that replay must skip: its effect was undone live. A
    /// revision-guarded edit recorded after an observable model rollback is an audit entry with
    /// `requires: ["revision"]`: the rollback bump is not a journal entry, so replaying the
    /// earlier entries cannot reach the revision the edit was checked against.
    pub fn journal_records(&self) -> Vec<Json> {
        self.journal
            .iter()
            .enumerate()
            .map(|(index, (id, params))| {
                let mut requires = self.journal.requires.get(index).cloned().unwrap_or_default();
                // Entries of an undo group that is still open are not committed yet: a paused
                // debugger can roll them back after a consumer has exported the journal.
                let sequence = self.journal.sequence(index);
                let doc = self.journal.doc(index);
                let pending = self.journal.output_groups(index).iter().any(|id| self.groups.iter().any(|g| g.id == *id))
                    || self.groups.iter().any(|g| Some(g.doc) == doc && sequence.is_some_and(|sequence| sequence >= g.journal_start));
                if pending && !requires.iter().any(|r| r == "pending") {
                    requires.push("pending".to_string());
                }
                let mut record = json!({"command": id, "params": params, "replayable": requires.is_empty()});
                if !requires.is_empty() {
                    record["requires"] = json!(requires);
                }
                record
            })
            .collect()
    }

    pub fn commands(&self) -> Vec<CommandInfo> {
        command_specs().iter().map(|c| c.info(self)).collect()
    }

    /// Runs a command by id. Undoable commands record a history step when the workbook changed,
    /// unless an undo group is open on the document (the group then makes the step).
    /// Panics inside commands are caught and reported; the workbook is restored.
    pub fn execute(&mut self, id: &str, params: Json) -> Result<Json> {
        let spec = find_command(id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        if self.depth == 0 {
            self.wrapper_journal_depth = None;
        }
        self.check_script_model_scope(id)?;
        self.check_enabled(id, spec)?;
        // A debugger whose undo group something else ended locks nothing any more (`macro.debug`
        // itself says that the run had ended).
        self.drop_ended_debugger(id);
        let query = !spec.journal && !spec.undoable;
        // While a macro is being debugged its undo group is open, and its workbook is locked:
        // between steps only the debugger, queries and commands that look around run there
        // (`macros::debug::LOOKS_AROUND`). Anything else waits, undoable or not (saving, view
        // modes, stopping Record Actions, which saves a script), also when another command runs
        // it. Only the run's own steps go ahead. Other workbooks stay editable.
        self.check_debugger_lock(id, query)?;
        self.claim_model_group(id)?;
        let before = self.active().map(|d| (d.uid, d.wb.clone(), d.selection.clone()));
        let dax_revision_before = self.dax_revision;
        // The document's dependency bookkeeping before this command: an undo restores it.
        let deps_before = HistoryDeps {
            derived_groups: self.active().and_then(|d| self.derived_groups.get(&d.uid).cloned()).unwrap_or_default(),
            history_unsafe: self.active().is_some_and(|d| self.history_unsafe.contains(&d.uid)),
        };
        // Whether this command's journal record replays its workbook change (filled in by
        // `finish_journal`).
        let mut journal_replayed = false;
        // A dry run inside this command that a panic cuts short leaves journaling paused and its
        // touch log open; the panic branch puts both back.
        let paused_before = self.journal_paused;
        let params = normalized_params(params);
        let consumes_clipboard = self.paste_consumes_clipboard(id, &params);
        let paste_uses_discarded_clipboard = consumes_clipboard && self.clipboard_discarded;
        let (first_group, group_epoch) = (self.next_group, self.group_epoch);
        // Whether a group was open on the document before the command, and how long its history was.
        let start = before.as_ref().and_then(|(uid, ..)| self.docs.iter().find(|d| d.uid == *uid).map(|d| (self.in_group(*uid), d.undo.len())));
        // The document's replayable-record count before the command: a wrapper's history entry
        // counts the nested replayable records its command applied from this, so a nested Undo
        // that shrinks the undo stack below the command's start still counts.
        let replay_seq_before = before.as_ref().and_then(|(uid, ..)| self.docs.iter().find(|d| d.uid == *uid).map(|d| d.replay_seq));
        // A command that panics leaves the history as it found it: the steps commands nested in it
        // made or undid, and the redo history they cleared, come back. A length is not enough,
        // because a nested `edit.undo` removes entries. A query runs nothing that changes the
        // history (`every_query_leaves_the_history_alone` runs each one), so it needs no
        // copy; front ends run queries all the time.
        let history_before = before.as_ref().filter(|_| !query).and_then(|(uid, ..)| {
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
        let marked = self.push_command_mark(doc_uid, start);
        self.pending_history = HistoryRefs::default();
        self.depth = self.depth.saturating_add(1);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (spec.run)(self, &params)));
        self.depth = self.depth.saturating_sub(1);
        self.pop_command_mark(marked);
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
                self.rollback_groups_from(first_group);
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
                        push_entry(&mut d.undo, label, wb, &d.wb, selection, deps_before.clone(), false);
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
                    self.flush_cut_cancellation();
                    self.trim_history();
                    self.group_step = None;
                }
                self.release_redundant_dax_snapshots();
                return Err(EngineError::Internal(id.to_string(), msg));
            }
        };
        // A command that fails leaves none of its own undo groups open (a `?` between
        // `group_begin` and `group_end`): each is rolled back as `group_rollback` does. Only a
        // command that succeeds keeps a group it opened (a debugger's start).
        self.rollback_if_failed(&result, first_group);
        let workbook_changed = before.as_ref().is_some_and(|(uid, wb, _)| self.docs.iter().any(|d| d.uid == *uid && !Arc::ptr_eq(&d.wb, wb)));
        if result.is_ok()
            && ((spec.undoable && id != "macro.debug" && workbook_changed)
                || (macros::debug::touches_model(id) && self.dax_revision != dax_revision_before))
            && let Some(doc) = doc_uid
        {
            for group in self.groups.iter_mut().filter(|group| group.doc == doc) {
                group.edited = true;
                if workbook_changed {
                    group.workbook_edited = true;
                }
            }
        }
        let mut journal_pushed = false;
        let mut step_history: Vec<u64> = Vec::new();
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
            self.record_command(id, &params, &result, place, opened_dialog, changed);
            if self.journal_paused == 0 {
                journal_replayed = self.finish_journal(
                    id,
                    &params,
                    doc_uid,
                    JournalFlags { consumes_clipboard, paste_uses_discarded_clipboard, changed, history_before: deps_before.history_unsafe },
                );
                journal_pushed = true;
            }
        }
        // An Undo/Redo names the history entries it popped and the ones it pushed onto the other
        // stack, so a rollback that discards a record can tell which inverses still replay.
        let pending_history = std::mem::take(&mut self.pending_history);
        if journal_pushed {
            self.journal.set_last_history(pending_history.consumed, pending_history.produced);
        }
        if result.is_ok() && self.clipboard.is_none() {
            self.clipboard_groups.clear();
            self.clipboard_discarded = false;
            self.clipboard_requires.clear();
        }
        if id == "control.press" && self.wrapper_journal_depth == Some(self.depth + 1) {
            self.wrapper_journal_depth = None;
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
                    let id = push_entry(&mut d.undo, label, step.after.clone(), &d.wb, step.selection.clone(), deps_before.clone(), journal_replayed);
                    step_history.push(id);
                    d.redo.clear();
                }
            } else {
                let mut label = label;
                let mut replay_applied = journal_replayed;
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
                    // Replayable nested records a group opened by this command wrote stay in the
                    // replayed workbook even when the wrapper's own record is skipped.
                    d.undo.truncate(len);
                }
                // A wrapper that runs commands without an undo group (`automate.runScript`) leaves
                // their steps beneath its own: replayable nested records stay in the replayed
                // workbook even when the wrapper's own record is skipped.
                if let Some(before) = replay_seq_before {
                    replay_applied |= d.replay_seq != before;
                }
                let id = push_entry(&mut d.undo, label, wb, &d.wb, sel, deps_before.clone(), replay_applied);
                step_history.push(id);
                d.redo.clear();
            }
            // Inside a group the redo history waits for the group: `group_end` clears it when the
            // group becomes a step, and `group_rollback` puts it back as it was.
            d.revision += 1;
        }
        if journal_pushed {
            for id in step_history {
                self.journal.add_last_produced(id);
            }
        }
        // The history limit applies once the outermost command has collapsed its steps, so the
        // lengths it compared stay true. Meanwhile the steps made inside it are bounded on their own.
        if self.depth == 0 {
            self.flush_cut_cancellation();
            self.trim_history();
            self.group_step = None;
        } else if let Some(uid) = doc_uid {
            self.bound_tail(uid);
        }
        // A rejected edit or a preview that restored the state leaves no change to undo: release
        // any snapshot that no longer differs from the current model, so ownership of an unchanged
        // model does not block other workbooks.
        self.release_redundant_dax_snapshots();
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
            derived_groups: self.derived_groups.get(&d.uid).cloned().unwrap_or_default(),
            history_unsafe: self.history_unsafe.contains(&d.uid),
            replay_applied: false,
            enclosing_replay: self.groups.iter().filter(|group| group.doc == d.uid).map(|group| (group.id, group.replay_applied)).collect(),
            replay_seq: d.replay_seq,
            workbook_edited: false,
            id: self.next_group,
            doc: d.uid,
            label: label.trim_end_matches('…').to_string(),
            start: d.undo.len(),
            wb: d.wb.clone(),
            selection: d.selection.clone(),
            dax: None,
            dax_revision_start: None,
            journal_start: self.journal.next_sequence(),
            edited: false,
            redo: d.redo.clone(),
            recorded: self.recorder.as_ref().map(record::Recorder::mark),
            remapped_cut: false,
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
            push_entry(
                &mut d.undo,
                g.label,
                g.wb,
                &d.wb,
                g.selection,
                HistoryDeps { derived_groups: g.derived_groups.clone(), history_unsafe: g.history_unsafe },
                g.replay_applied,
            );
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
        self.release_redundant_dax_snapshots();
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

    /// Drops a debugger whose undo group something else ended.
    fn drop_ended_debugger(&mut self, id: &str) {
        if id != "macro.debug" {
            macros::debug::drop_if_ended(self);
        }
    }

    /// Pushes the command's history mark; returns whether one was pushed.
    fn push_command_mark(&mut self, doc: Option<u64>, start: Option<(bool, usize)>) -> bool {
        let Some((doc, (_, len))) = doc.zip(start) else { return false };
        self.marks.push((doc, len));
        true
    }

    /// Pops the command's history mark when [`Self::push_command_mark`] pushed one.
    fn pop_command_mark(&mut self, marked: bool) {
        if marked {
            self.marks.pop();
        }
    }

    /// Rolls back the groups a failed command opened.
    fn rollback_if_failed(&mut self, result: &Result<Json>, first_group: u64) {
        if result.is_err() {
            self.rollback_groups_from(first_group);
        }
    }

    /// Refuses a command whose enabled check rejects it.
    fn check_enabled(&self, id: &str, spec: &CommandSpec) -> Result<()> {
        if let Err(why) = (spec.enabled)(self) {
            return Err(EngineError::Disabled(id.to_string(), why));
        }
        Ok(())
    }

    /// Refuses a stored script's command that would change the session-wide Data Model, including
    /// a nested macro step (ordinary macro runs use a file-only sandbox).
    fn check_script_model_scope(&self, id: &str) -> Result<()> {
        if id.starts_with("dataModel.") && crate::io::ScriptSandbox::active_script() {
            return Err(EngineError::Disabled(id.to_string(), "scripts can't change the Data Model: it is shared by every workbook".into()));
        }
        Ok(())
    }

    /// Refuses a command while a paused macro debugger locks its workbook, except the commands
    /// that may look around between its steps.
    fn check_debugger_lock(&self, id: &str, query: bool) -> Result<()> {
        let locked = self.active().is_some_and(|d| self.macro_debug.as_ref().is_some_and(|m| m.locks(d.uid) && !m.stepping()));
        if locked && !macros::debug::runs_while_locked(id, query) {
            return Err(EngineError::Disabled(id.to_string(), macros::debug::BUSY.into()));
        }
        Ok(())
    }

    /// Claims the session-wide Data Model for an undo group on the active workbook: refuses a
    /// model-state command while a paused debugger locks the model or another workbook's group
    /// owns a model snapshot, and gives the active workbook's open groups the snapshot their
    /// rollback restores. A group that never touches the model owns no snapshot.
    fn claim_model_group(&mut self, id: &str) -> Result<()> {
        if !macros::debug::touches_model(id) {
            return Ok(());
        }
        // While a macro debugger is paused its undo group owns the Data Model: it snapshots the
        // model at the start and Stop without Keep / a failed step restores that snapshot, while
        // the debugged workbook's own lock only stops commands there. Refusing other model-state
        // commands (for example on another workbook) keeps that work from being silently
        // discarded by the rollback; ordinary workbook edits stay available. A step's nested
        // commands run with `stepping()` true.
        if self.macro_debug.as_ref().is_some_and(|m| !m.stepping()) {
            return Err(EngineError::Disabled(id.to_string(), macros::debug::MODEL_BUSY.into()));
        }
        // A group takes a snapshot of the Data Model the first time a model-state command runs
        // in it (on its own workbook), so rolling back a workbook group does not revert model
        // edits another workbook made. While one workbook's group owns a snapshot, another
        // workbook's model-state commands wait: its rollback would otherwise discard them.
        let Some(uid) = self.active().map(|d| d.uid) else { return Ok(()) };
        if self.groups.iter().any(|g| g.doc != uid && g.dax.is_some()) {
            return Err(EngineError::Disabled(id.to_string(), MODEL_GROUP_BUSY.into()));
        }
        if self.groups.iter().any(|g| g.doc == uid && g.dax.is_none()) {
            let snapshot = DaxSnapshot {
                model: self.dax_model.clone(),
                view: self.dax_view.clone(),
                metadata: self.dax_metadata.clone(),
                revision: self.dax_revision,
            };
            for g in self.groups.iter_mut().filter(|g| g.doc == uid && g.dax.is_none()) {
                g.dax = Some(snapshot.clone());
                // A released snapshot may leave the group's first revision marker behind;
                // reacquiring the snapshot must not move that marker forward.
                g.dax_revision_start.get_or_insert(self.dax_revision);
            }
        }
        Ok(())
    }

    /// Notes that the running wrapper command has nested executable records of its own.
    pub(crate) fn note_journal_wrapper(&mut self) {
        self.wrapper_journal_depth = Some(self.depth);
    }

    /// Marks the journal entries recorded since `start` as discarded by the rollback that just
    /// happened, so replay skips commands whose effect is no longer live. A published file output
    /// recorded after discarded edits is not itself undone, but replaying it against the restored
    /// workbook would replace the artifact with different contents, so it is audit-only too.
    fn mark_rolled_back_journal(&mut self, start: u64, doc: u64, group_ids: &[u64]) {
        self.rolled_back_groups.extend(group_ids.iter().copied());
        if self.clipboard_groups.iter().any(|id| group_ids.contains(id)) {
            self.clipboard_discarded = true;
        }
        if self.format_painter_groups.iter().any(|id| group_ids.contains(id)) {
            self.format_painter_discarded = true;
        }
        let mut retrospectively_discarded = Vec::new();
        // History entries created by records this rollback makes audit-only vanish from replay's
        // undo/redo stacks; an inverse that consumed one cannot replay over the missing step.
        let mut dead_history: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
        for index in 0..self.journal.len() {
            let in_group = self.journal.sequence(index).is_some_and(|sequence| sequence >= start) && self.journal.doc(index) == Some(doc);
            let id = self.journal.get(index).map(|(id, _)| id.clone()).unwrap_or_default();
            let depends = self.journal.output_groups(index).iter().any(|id| group_ids.contains(id));
            let discarded = in_group
                && (macros::debug::touches_model(&id)
                    || matches!(id.as_str(), "macro.debug" | "macro.run" | "automate.runScript" | "control.press")
                    || id.starts_with("selection.")
                    || matches!(id.as_str(), "edit.goTo" | "edit.goToSpecial" | "edit.find" | "edit.selectAll")
                    || crate::find_command(&id).is_some_and(|spec| spec.undoable));
            if discarded {
                self.journal.add_requirement(index, "rollback");
                if let Some(history) = self.journal.history(index) {
                    dead_history.extend(history.produced.iter().copied());
                }
            } else if depends {
                self.journal.add_requirement(index, "discarded");
                if let Some(history) = self.journal.history(index) {
                    dead_history.extend(history.produced.iter().copied());
                }
                if crate::find_command(&id).is_some_and(|spec| spec.undoable) {
                    retrospectively_discarded.push(index);
                }
            }
        }
        // A record that depended on the rolled-back group is skipped by replay from now on. The
        // document's history can no longer reproduce its step, so the Undo/Redo records that
        // consumed that step are audit-only too; an unrelated Undo (whose step still exists in
        // replay) stays replayable.
        for index in retrospectively_discarded {
            if let Some(target) = self.journal.doc(index) {
                self.history_unsafe.insert(target);
            }
        }
        for index in 0..self.journal.len() {
            let undo_or_redo = self.journal.get(index).is_some_and(|(id, _)| matches!(id.as_str(), "edit.undo" | "edit.redo"));
            if !undo_or_redo {
                continue;
            }
            let Some(history) = self.journal.history(index) else { continue };
            let (consumed, produced) = (history.consumed.clone(), history.produced.clone());
            if consumed.is_empty() || !consumed.iter().any(|id| dead_history.contains(id)) {
                continue;
            }
            self.journal.add_requirement(index, "discarded");
            for id in &produced {
                dead_history.insert(*id);
            }
            // Skipping an inverse that also reverted a step replay still holds leaves that step
            // applied in replay: the divergence must reach the outputs that read the document.
            let divergent = consumed.iter().any(|id| !dead_history.contains(id));
            let Some(target) = self.journal.doc(index) else { continue };
            self.history_unsafe.insert(target);
            if !divergent {
                continue;
            }
            for later in index + 1..self.journal.len() {
                if self.journal.doc(later) != Some(target) {
                    continue;
                }
                let id = self.journal.get(later).map(|(id, _)| id.clone()).unwrap_or_default();
                if matches!(id.as_str(), "edit.undo" | "edit.redo") {
                    self.journal.add_requirement(later, "history");
                    if let Some(history) = self.journal.history(later) {
                        dead_history.extend(history.produced.iter().copied());
                    }
                } else if is_external_output(&id) || matches!(id.as_str(), "edit.copy" | "edit.cut" | "range.move") {
                    self.journal.add_requirement(later, "history");
                }
            }
        }
    }

    /// Existing revision-guarded records after `start` depend on the revision sequence the
    /// rollback just invalidated, including records from other workbooks.
    fn mark_revision_guarded_since(&mut self, start: u64) {
        for index in 0..self.journal.len() {
            let in_scope = self.journal.sequence(index).is_some_and(|sequence| sequence >= start);
            let guarded = self.journal.get(index).is_some_and(|(_, params)| params.get("revision").is_some_and(|value| !value.is_null()));
            if in_scope && guarded {
                self.journal.add_requirement(index, "revision");
            }
        }
    }

    /// Cancels a pending cut of `doc` (with its provenance): a rollback or an Undo/Redo just
    /// replaced the workbook whose cells it named, so a later paste must not move unrelated cells.
    /// An ordinary copy keeps its snapshot and is left as it is.
    pub(crate) fn cancel_pending_cut(&mut self, doc: u64) {
        if !self.clipboard.as_ref().is_some_and(|c| c.cut && c.doc_uid == doc) {
            return;
        }
        self.clipboard = None;
        self.clipboard_groups.clear();
        self.clipboard_discarded = false;
        self.clipboard_requires.clear();
        self.cut_cancelled = Some(doc);
        if self.depth == 0 {
            self.flush_cut_cancellation();
        }
    }

    /// Journals a cancelled cut once the outermost command has settled: the record clears the
    /// clipboard only (the format painter stays), so a replay drops the cut the live session
    /// dropped. Nothing is recorded when a failed compound command puts the cut it saved back
    /// (that path clears the pending cancellation) or while a preview runs (a dry run journals
    /// nothing). A later replayable copy or cut also clears it as it is captured: replay refills
    /// the clipboard with it, while an audit-only one is skipped and the record must stand.
    fn flush_cut_cancellation(&mut self) {
        let Some(doc) = self.cut_cancelled.take() else { return };
        if self.journal_paused > 0 {
            return;
        }
        let params = json!({"keepFormatPainter": true});
        let (journal_params, requires) = self.journal_entry("edit.clearClipboard", &params);
        self.push_journal("edit.clearClipboard", journal_params, requires, doc, Vec::new());
    }

    /// Ends an undo group by putting back the workbook, selection, undo and redo history as they
    /// were when it began.
    pub fn group_rollback(&mut self, token: GroupToken) -> Result<()> {
        let g = self.take_group(&token)?;
        // A kept cut that an insertion remapped in this group names cells the rollback is about
        // to put back somewhere else; cancel it rather than let a later paste move unrelated
        // cells. The cancellation is journaled too, so a replay drops the cut as the live session
        // did (a failed compound command that puts the clipboard back records nothing).
        if g.remapped_cut {
            self.cancel_pending_cut(g.doc);
        }
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == g.doc) else { return Ok(()) };
        if !Arc::ptr_eq(&d.wb, &g.wb) {
            d.wb = g.wb;
            d.calc.rebuild(&d.wb);
        }
        d.selection = g.selection;
        d.undo.truncate(g.start);
        d.redo = g.redo;
        d.replay_seq = g.replay_seq;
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
        let live_revision = self.dax_revision;
        let model_revision_start = g.dax_revision_start;
        let mut diverged = false;
        if let Some(snapshot) = g.dax {
            self.dax_model = snapshot.model;
            self.dax_view = snapshot.view;
            self.dax_metadata = snapshot.metadata;
            // An observable rollback allocates a fresh revision: restoring the snapshot must not
            // make a revision number that was already handed out reusable for a later model state.
            if live_revision != snapshot.revision {
                self.dax_revision = self.dax_revision.wrapping_add(1);
                diverged = true;
            }
        }
        if model_revision_start.is_some_and(|start| live_revision != start) {
            // Even a content-no-op model edit advanced the revision; the discarded journal entries
            // are skipped on replay, so later revision-guarded edits cannot be replayed straight.
            diverged = true;
        }
        if diverged {
            // The rollback is not a journal entry, so a straight replay cannot follow the
            // revision sequence any more: existing and later guarded edits become audit entries.
            self.journal_revisions_diverged = true;
            self.mark_revision_guarded_since(g.journal_start);
        }
        self.mark_rolled_back_journal(g.journal_start, g.doc, std::slice::from_ref(&g.id));
        let doc_id = g.doc;
        self.derived_groups.insert(doc_id, g.derived_groups);
        if g.history_unsafe || self.history_diverged.contains(&doc_id) {
            self.history_unsafe.insert(doc_id);
        } else {
            self.history_unsafe.remove(&doc_id);
        }
        // An inner rollback can revert every edit an enclosing group had accumulated, while the
        // outer group's `edited` flag was set whenever any nested command succeeded. Recompute
        // each remaining group's dependency from its own snapshot so later exports only depend on
        // edits that are still present.
        if let Some(d) = self.docs.iter().find(|d| d.uid == doc_id) {
            for outer in self.groups.iter_mut().filter(|outer| outer.doc == doc_id) {
                if let Some((_, replay)) = g.enclosing_replay.iter().find(|(id, _)| *id == outer.id) {
                    outer.replay_applied = *replay;
                }
                let workbook_changed = !Arc::ptr_eq(&d.wb, &outer.wb);
                let model_changed = outer.dax.as_ref().is_some_and(|snapshot| {
                    snapshot.view != self.dax_view || snapshot.metadata != self.dax_metadata || !same_model_snapshot(&snapshot.model, &self.dax_model)
                });
                outer.edited = workbook_changed || model_changed;
                outer.workbook_edited = workbook_changed;
            }
        }
        self.release_redundant_dax_snapshots();
        Ok(())
    }

    /// Releases every open group's Data Model snapshot whose model, view and metadata no longer
    /// differ from the current state: the edit it guarded was rejected atomically, a `macro.check`
    /// preview restored the state, or an inner rollback restored it with a fresh revision. A
    /// revision difference alone does not need a snapshot when there is no state left to restore.
    pub(crate) fn release_redundant_dax_snapshots(&mut self) {
        let Self { groups, dax_model, dax_view, dax_metadata, dax_revision, .. } = self;
        for index in (0..groups.len()).rev() {
            let doc = groups[index].doc;
            // An inner group's rollback can still restore a different model; keep the outer
            // snapshot until the inner group has released its own.
            if groups[index + 1..].iter().any(|inner| inner.doc == doc && inner.dax.is_some()) {
                continue;
            }
            let redundant = groups[index].dax.as_ref().is_some_and(|snapshot| {
                snapshot.view == *dax_view && snapshot.metadata == *dax_metadata && same_model_snapshot(&snapshot.model, dax_model)
            });
            if redundant {
                groups[index].dax = None;
                // A rejected edit never moved the revision: drop the marker it claimed. A
                // successful content-no-op edit did move it, so its marker stays.
                if groups[index].dax_revision_start == Some(*dax_revision) {
                    groups[index].dax_revision_start = None;
                }
            }
        }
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
