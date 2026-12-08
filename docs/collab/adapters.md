# Adapter plan — preliminary until the `craft-libs` contracts land

This page is **preliminary**: the live-collaboration contracts (`craft-libs` session, presence,
`Texts`, commit) are not merged, so nothing here is pinned and the app does not name a contract
revision. It records the app-side increments and how the closed `#3613` branch maps onto the
contract surfaces, so the adapter PR starts from an inventory instead of a rewrite.

Base: fork `main` `640fbf22` (the reachable base this branch is built and pushed on).
Branch: `collab/adapter-increment1`.

## Increment 1 in this branch: `crates/collab-adapter`

One crate, app side only, no protocol type and no transport:

| piece | what it does |
|---|---|
| `SheetKey` | a session-stable sheet identity; the initial sheets are keyed by position, an added sheet carries the key the author chose. A rename or reorder does not retarget an edit. |
| `ChangeSet` | the ordered unit: `version`, `actor`, `origin` (edit/undo/redo) and `ops`. JSON-serialisable as-is. |
| `Op` | cell write (`Auto` input like the formula bar, or `Blank`), merge, unmerge, sheet rename, sheet add; `RestoreCell` is reserved for undo/redo. |
| `Document::apply_ops` (internal) | validates the whole set on a copy of the workbook, commits only if every op succeeds, then recalculates with `gridcraft_calc::Calc`. Callers enter through `Replica::author` or `Replica::apply_remote`. |
| `Replica::author` / `apply_remote` | a viewer is refused locally; a remote version at or below the held one is a replay (duplicate), a gap is refused. |
| per-actor history | cell-only sets are inverted from exact cell snapshots; a cell's picture travels with its snapshot, and a formula's or Python cell's cached result is not part of the comparison. An undo is a new ordered change set and is refused when a peer changed — or wrote and then reverted — one of its cells; any remote write clears the redo stack. |

Scale in this increment: 5 conformance scenarios (two replicas converge on cells and formulas; a
structural command lands on both; a viewer is refused locally and still receives; undo reverses
only its actor's step; redo puts the step back on every replica) plus merge, add-sheet, replay,
version-gap, undo-conflict and wire-round-trip cases.

Not in increment 1, on purpose: row/column insert and delete, sheet delete/move, presence, roles
beyond the local viewer gate, commit to `.xlsx`, snapshots and reconnect. Three local limits to
know while reading the tests: typed dates do not apply their automatic number format yet (the
value is right, the cell format is not), a bare number typed into a percentage-formatted cell is
stored as-is instead of being divided by 100 the way the app's formula-bar rule does, and
volatile functions (`NOW`, `RAND`) are evaluated by each replica, so their results need to travel
in the ordered set before they can be asserted across replicas.

## Increment 2 in this branch: structural lines and sheets

| piece | what it does |
|---|---|
| `Axis` | `Rows` or `Cols` in the wire form, independent of the formula crate's non-serialisable `adjust::Axis`. |
| `Op::InsertLines` / `Op::DeleteLines` | insert or delete `count` rows/columns before/at a 0-based index. Cells move, and every formula, legacy array range, defined name and sparkline source that refers into the sheet is rewritten with the formula crate's `adjust` — the model rule this crate applies (see increment 5; upstream's command path has its own equivalent implementation). |
| `Op::DeleteSheet` / `Op::MoveSheet` | remove a sheet (references to it become `#REF!`, its scoped names go, later scopes shift) or move it to a new position. A delete refuses to leave the workbook without a visible sheet; both refuse a protected structure. |
| `DocumentImage` | the workbook plus the `SheetKey` order at one point of history. A structural edit cannot be inverted cell by cell — a deleted row's content is gone and other sheets' references have been rewritten — so the step records the image on both sides. |
| `Op::RestoreStructure` | reserved for undo/redo; replaces the workbook and key order with an image. |
| structural undo | accepted only while the document still equals the step's `after` image, so a peer's later write is refused with `EditError::StructureChanged` rather than silently overwritten. A remote structural set still clears the receiver's history, because its images no longer describe the document. |

Scale in increment 2: row insert/delete, column insert, sheet delete, sheet move, structural
undo and redo with convergence on two replicas, a refused structural undo after a peer write, a
wire round trip of a structural set and of its image, and the last-sheet refusal.

Limits of this increment, closed or refused by increment 5 below: floating objects, PivotTables,
a table's column list on whole-column insert, Python `xl(...)` literals and `Sheet::preserved`.

## Increment 3 in this branch: presence and the relay's role check

| piece | what it does |
|---|---|
| `PresenceKind` / `PresenceValue` | the ephemeral kinds RFC-0020 names for a sheet: active sheet, cursor, selection and viewport. A value fixes its kind, so a cursor cannot be stored under the selection key. |
| `Presence` | latest-wins state per peer and kind, a snapshot for a joining peer, immediate removal on leave and a TTL expiry driven by a caller-supplied tick. It has no serde form and never enters a `ChangeSet` or a `DocumentImage`; announcing does not change the document version. |
| `Room` | the relay seam: `join`/`grant`/`revoke` hold the role the server read from the token, `announce` accepts presence from viewers too, and `submit` applies the role to every set. |
| `Room::submit` | the author is overwritten from the session (`sub`), never taken from the change set; a viewer is refused with `ApplyError::Forbidden` even if it bypasses `Replica::author`; a reserved undo/redo op is refused with `ApplyError::ReservedOp` even from an editor. |

Scale in increment 3: latest-wins per peer and kind, presence leaves the document and version
untouched, a viewer is visible in presence but refused on the relay, a forged author is ignored,
revocation drops both write access and presence, a joiner receives the others' presence, a silent
peer expires after the TTL, and an editor cannot smuggle a reserved op through the relay.

Limits of this increment: the room is an in-process conformance double, not the transport; it does
not assign versions or dedupe replayed sets, which stay behind the session trait. Role changes take
effect through `grant`/`revoke` only, as ADR-0008 requires a new token.

## Increment 4 in this branch: commit `.xlsx` and reconnect

| piece | what it does |
|---|---|
| `Commit` | the saved workbook bytes plus the session `version` and `SheetKey` order. The cabinet stores only `bytes`; the envelope keeps the rest, because the model has no stable sheet id and the file handed over must stay a plain `.xlsx`. |
| `Replica::commit` | writes the current workbook through the app's own `gridcraft_xlsx::write_xlsx`, so styles, formulas, tables and the rest go through the normal save path. |
| `Replica::from_commit` | reads a snapshot back, restores the keys and version, recalculates the caches and starts with empty history — a fresh join. |
| `Replica::reconnect` | replays the ordered sets after the held version. A set at or below it is a replay and changes nothing, the first gap stops with `VersionGap`, and the replica keeps its own undo history because it is the same client. |

Scale in increment 4: a commit round-trips values, a formula, a merge and an added sheet's key; a
reconnecting replica applies only the missed sets and tolerates a full replay; a gap leaves it where
it was; a snapshot plus its tail reaches the author's values; and a reconnect keeps the client's own
undo step usable.

Limits: the commit carries the modelled workbook, so the `Sheet::preserved` and sheet-file-id limit
of increment 2 still applies to a saved file; the version and key order travel outside the file; an
external file change still belongs to the cabinet's `409` path, not to this crate; the reconnect
tail is whatever the relay keeps, and compaction is its concern.

## Increment 5 in this branch: the structural limits, carried or refused

The rule for a line edit lives in `gridcraft-model` — `Sheet::shift_features`,
`Workbook::rewrite_refs`, `Sheet::rewrite_attached_refs`, `Table::shift_columns` — and this crate
calls it. Upstream `main` (`a812c942`) rewrote the same rule in place in
`crates/engine/src/cmd/sheet.rs` (`shift_sheet_features`, plus rehosted conditional-format and
validation formulas and the pivot data index) while this branch moved it to the model. The two
versions are close but not one: the model rule adds the floating-object anchor modes and the table
column list, upstream's adds the rehosted rule formulas and the pivot index. The branch therefore
leaves the two engine files at their base and keeps the model rule for replicated changes; moving
the command path onto the model rule is the next follow-up against upstream's new code.

| piece | what it does |
|---|---|
| floating objects | a chart, image, shape, slicer or form control follows its anchor per its `AnchorMode`: absolute stays, move-only follows and keeps its size, move-and-size is re-fitted to the lines it lands on; a deleted anchor line collapses onto its replacement. A chart's series, categories, name, bubble sizes and source block, and a control's linked cell, are rewritten with everything else. |
| PivotTables | the report anchor and the area it last wrote follow the lines; a range source grows or shrinks, a table or defined-name source keeps its text. A PivotChart's `Sheet!PivotTable` link follows a sheet rename. |
| tables | whole-column insert inside a table adds a column whose name no other column shares, and whole-column delete removes the matching columns. |
| Python `xl("…")` | literals are rewritten through `gridcraft_model::python::rewrite_xl`; a deleted or resized reference makes the cached result stale, so the cell becomes new code (`#BLOCKED!`) and its spill goes. |
| `Sheet::preserved`, `file_id`, `uid` | never on the wire and never in a `DocumentImage`; a receiver of `Op::RestoreStructure` keeps its own per `SheetKey`. A commit still carries them, because the bytes go through the app's `write_xlsx`. |

Two refusals keep a set honest, and neither leaves the document moved:

- `ApplyError::Unsupported` — a line edit on a sheet whose kept file content draws form controls
  or embedded objects (their anchors live in raw legacy VML the model cannot move), and a Python
  rewrite whose new code would not fit one cell. The whole set is refused.
- `ApplyError::Stale` — an `Op::RestoreStructure` image whose recorded `version` is at or after the
  set that carries it. An image can only be a state the document has already been through, so a
  peer cannot teleport the session into an arbitrary workbook.

Scale in increment 5: a chart under move-and-size, move-only and absolute anchors on two replicas,
with its series rewritten; a table gaining a column; a pivot's anchor, last-written area and
source; a Python literal growing, and a lost reference blocking its cell; a rewrite that would not
fit; a sheet with kept controls; a structural undo that keeps the receiver's file id and kept
parts; and a stale image refused.

## Increment 6 in this branch: the engine half on the model rule

The command path now calls the same rule as a replicated set. `home.insertRows`/`insertColumns`,
`home.deleteRows`/`deleteColumns`, Insert/Delete Cells and a cut-move use `Sheet::shift_features`,
`Table::shift_columns`, `range_after` and `Workbook::rewrite_refs`; the engine's copies
(`shift_sheet_features`, `shift_anchor`, `map_range`, `shift_table_columns` and the body of
`rewrite_all_formulas`) are gone. An app command and an `Op::InsertLines`/`Op::DeleteLines` now
move one document.

The port lives on `fork:engine/adapter-increment6` (fork PR `copoka/gridcraft#9`), not on `#5230`.
Upstream `main` rewrote `crates/engine/src/cmd/sheet.rs` and `edit/paste_special.rs` in place, so a
branch that edits them conflicts at merge time; carrying it on `#5230` would break the
`merge-tree`-clean invariant the workflow-scoped push already forced (`STATUS.md` §41). The branch
is the source and the semantic patch
`20261208/gridcraft-5230-increment5-on-main.patch` is the main-side starting point.

Four conformance cases build one document with a formula, a merge, a chart and a Python `xl(…)`
literal (the row cases also carry a table), run the command and the matching change set on two
copies, and compare the workbooks. Two engine-side behaviours stay outside the rule and outside the
cases: line-format inheritance (a new line takes the format of the line above, which the adapter
does not do, and the cases insert at the top to avoid it) and a table's header-cell sync after a
column edit (`tables::sync_headers`, which the cases avoid by running column edits without a table).
Carrying both into the model is part of the follow-up.

## Contract surfaces this adapter must meet

1. **Session.** Ordered submission with opaque scope locks; `crdt.*` passthrough. `ChangeSet` is
   the ordered payload this crate applies; the transport, leases and version assignment stay
   behind the contract trait.
2. **Presence.** Ephemeral latest-wins per peer and kind, never in the document, allowed without
   edit permission. `Presence`/`Room` are the app-side seam; `SheetKey` is the sheet identity
   presence carries.
3. **Text.** `Texts` behind the engine; `craft-crdt` only through the differential oracle. This
   crate has no text path, so it neither replaces nor duplicates `Texts`.
4. **Commit and roles.** Save stays the app's `.xlsx` path; `Replica::commit`/`from_commit` are the
   file seam and `Room::submit` is the authoritative role check. The transport's JWT, lease,
   revocation and snapshot compaction belong to the contract.

Anything that needs a new contract surface is an issue on `craft-libs`, not a local fork.

## Mapping of the closed `#3613` branch

| branch module | under this adapter |
|---|---|
| `crates/collab` | relay-side session; becomes the server half behind the session trait, unchanged as a backend. |
| `apps/gridcraft-collab-server` | relay binary: transport, JWT, journal, snapshots. Stays a backend the app does not name. |
| `crates/collab-client` | client session state (pending queue, resend, recovery). Its `Synced::apply_remote` becomes this crate's `Replica::apply_remote`; `Texts` replaces its text path. |
| `crates/collab-web` | browser transport; follows the web-host session messages. |
| engine/model/calc hooks | app-side policy; the equivalent of `apply_remote`/`apply_values` is this crate's commit path for now. |
| `ui-egui` glue | presence rendering and the viewer gate; the widget comes from the contracts slice. |

## Next increments

1. Contracts land in `craft-libs`; add the session trait and pin one revision (house rule 10).
2. Per-user history moves into the session; the room's version assignment and replay dedupe join it.
3. Lift the kept-VML refusal: shift the raw anchors in the legacy drawing (or model the controls it
   holds) so a line edit can move them instead of refusing.
