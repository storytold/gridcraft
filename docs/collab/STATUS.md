# Status — adapter increment 1

The protocol history lives on `feature/realtime-collaboration` (36 sections, closed as adapter
source under ADR-0021 §3). This page is the short log of the app-side adapter that is being carved
out of that branch on a reachable fork base.

## §1. `crates/collab-adapter`: change sets for sheets, cells and merges (2026-12-07)

Base: fork `main` `640fbf22`. Branch: `collab/adapter-increment1`. PR: `#5230` (MERGEABLE;
its own CI does not start for a fork head).

- New crate `crates/collab-adapter` (layer 4 in `xtask`): `SheetKey`, `ChangeSet`/`Op`,
  `Document::apply_ops` (internal; callers use `Replica::author`/`apply_remote`), per-actor
  undo/redo for cell writes.
- Sheet operations: rename (formula and defined-name references follow) and add. Cell writes use
  the formula-bar input rules, with the limits below; merges clear every cell but the anchor and
  unmerge removes every intersecting merged range in full. Every commit recalculates through
  `gridcraft_calc::Calc`, so dependent formulas agree on both replicas — except results that use
  volatile functions (`NOW`, `RAND`), which each replica evaluates locally until those results
  travel in the ordered set (`adapters.md`).
- Five scenarios ported from `crates/collab-client/tests/converge.rs` by name and assertion:
  two replicas converge on cells and formulas; a structural command lands on both; a viewer is
  refused locally and still receives; undo reverses only its actor's step; redo puts the step back.
  Extra cases: merge, add-sheet key stability, replay, version gap, undo conflict, wire round trip.
  All 11 adapter tests pass.
- `docs/collab/adapters.md` is preliminary until the `craft-libs` contracts are merged; nothing is
  pinned by this branch.
- Gate: the build host `agents` refused the configured key on 2026-12-07
  (`Permission denied (publickey,password)`, both key and password paths), so `cargo xtask ci` ran
  through the fork's CI on branch `gate/adapter-increment1` (fork PR #2): all 10 steps passed
  (i18n-report, fmt, clippy, test — 3566 tests, doctest, assets, layers, wasm, parity, keytips),
  including the 11 adapter tests. The gate branch differs from this head by one unrelated old-base
  lint fix (`needless_range_loop` in `crates/ui-egui/tests/it/ref_edit.rs`), which upstream `main`
  already changed; the final docs-only commit after that run does not change code.
- Queue: restore access to the `agents` host and re-run `cargo xtask ci` on the PR head; the
  upstream PR's CI still needs a maintainer to start the first run.

## §2. Review round: undo pictures, peer touches, reversed ranges (2026-12-07, 23:59Z)

This commit answers the seven CodeRabbit threads on `#5230` (five code, two docs); the adapter
tests and both documents move with it.

- A remote structural set now starts a new history, as a local one already did. A rename rewrites
  the formulas in the document but not the references stored in an undo snapshot, so an undo after
  a remote rename could bring back `#REF!`; `apply_remote` clears `undo` when `structural`.
- `CellState` records a peer touch when a remote set writes one of its cells, so undo refuses
  even when the peer later writes the actor's value back; a remote write still clears the redo
  stack, so a later redo reports `NothingToRedo`. Equal final content is no longer evidence that
  nothing happened.
- `same_content` compares content, not the cache: a formula's (or Python cell's) `value` is
  ignored, so a peer editing a precedent no longer produces a false `CellChanged`.
- `CellState` carries the cell picture, `Op::RestoreCell` carries it on the wire, and
  `restore_cell` puts it back; a write removes the picture, and undo restores it on every replica.
- `validate_range` requires ordered endpoints, so a reversed JSON range returns `InvalidRange`
  instead of underflowing in `count()`.
- `docs/collab/adapters.md` says "local or remote" for structural history and names the picture
  and cache rules; §1's convergence claim excludes volatile functions, as the plan already said.

Tests: 16 in `crates/collab-adapter` (five new: recalculated formula, peer write-back, remote
rename, picture restore, reversed range). Gate: `cargo xtask ci` on `gate/adapter-increment1`
through the fork's CI (fork PR #3), because `agents` still refuses the key; run 47953187161
passed all 10 steps with the 16 adapter tests, and the docs-only commit that carries this text
does not change code.

## 38. Increment 2: structural lines and sheets, and the undo image — head `39b7304d` (2026-12-08, 04:25Z)

`crates/collab-adapter` now carries the structural half of the adapter on the same PR #5230
(`collab/adapter-increment1`, base `640fbf22`, head `39b7304d`; 641 lines of code and tests, 68 of docs):

- `Op::InsertLines` / `Op::DeleteLines` for rows and columns: cells shift, and every formula,
  legacy array range, defined name and sparkline source that refers into the sheet is rewritten
  through `gridcraft_formula::adjust`; line formats, merges, conditional formats, validations,
  table ranges, autofilter, notes, links, cell pictures and the print area move with the lines.
- `Op::DeleteSheet` and `Op::MoveSheet` with the app's rules: references to a deleted sheet become
  `#REF!`, its scoped names go and later scopes shift; a move remaps the `SheetKey` order and the
  names' scopes, and a delete refuses to leave no visible sheet.
- `DocumentImage` (workbook plus key order) and the reserved `Op::RestoreStructure`: a structural
  edit records the image before and after it, and undo/redo apply an image only while the document
  still equals the recorded side. A peer's later write therefore gives
  `EditError::StructureChanged` instead of being overwritten; a remote structural set clears the
  receiver's history as before.

Nine conformance cases cover row insert, row delete, column insert, sheet delete, sheet move,
structural undo and redo on two replicas, a refused undo after a peer write, a wire round trip of
a structural set and its image, and the last-sheet refusal; the crate has 25 tests.

Gate: fork PR `copoka/gridcraft#4` (`gate/adapter-increment2`, `dc76a617` = `39b7304d` plus the
old-base lint fix) passed all ten steps of `cargo xtask ci` — run 47990709653, 25 adapter tests.
`agents` still refuses the key (`Permission denied`, no `~/.ssh/id_craft_build`, password path
refused too). Limits recorded in
`adapters.md`: floating objects and PivotTables are not shifted, a table does not grow its column
list on whole-column insert, Python `xl(...)` literals are not rewritten, and an image applied over
the wire does not carry `Sheet::preserved` or a sheet's file id.

## 39. Increments 3–4: presence, the relay role check, commit and reconnect — code head `173b1776` (2026-12-08, 06:40Z)

`crates/collab-adapter` now has the presence/role half and the file/reconnect half on PR #5230
(`collab/adapter-increment1`, base `640fbf22`; code head `173b1776`, docs on top):

- Presence: `PresenceKind` / `PresenceValue` (active sheet, cursor, selection, viewport), latest-wins
  per peer and kind, snapshot on join, leave and TTL; no serde form, never in a `ChangeSet`,
  `DocumentImage` or the version.
- `Room`: roles and identities come from the session, `submit` assigns the author from the session,
  a viewer gets `ApplyError::Forbidden` even past `Replica::author`, `revoke` drops writes and
  presence, and a reserved undo/redo op is refused at the relay.
- Commit: `Commit` is the `.xlsx` bytes plus the session version and `SheetKey` order; `commit` uses
  the app writer, `from_commit` restores keys and version and recalculates, and `reconnect` applies
  only the tail, treats older sets as replays, stops at the first gap and keeps local history.
- Nine conformance cases plus a rename-after-undo regression cover presence, roles, a round trip
  with a formula/merge/added key, tail-only catch-up, replay, a gap, snapshot plus tail, and a kept
  undo step. The crate has 39 tests.

Gate: fork PRs `copoka/gridcraft#5` and `#6` (`gate/adapter-increment3` `44f08ff4`, run
47998301020; `gate/adapter-increment4` `47522954`, run 48002365845): all ten steps of `cargo xtask
ci`, 39 adapter tests. `agents` still refuses the key (`Permission denied`, no
`~/.ssh/id_craft_build`, password path refused), so the fork CI is the gate.

Next: the increment-2 rewrite limits (floating objects, PivotTables, Python `xl(...)`,
`Sheet::preserved`), then the session contracts.

## 40. Increment 5: the structural limits, carried or refused — code head (2026-12-08)

The line-edit rule moved down into `crates/model/src/shift.rs` (`Sheet::shift_features`,
`Workbook::rewrite_refs`, `Sheet::rewrite_attached_refs`, `Table::shift_columns`, `range_after`);
the engine's Insert/Delete commands and `crates/collab-adapter` call it, so a replicated set and an
app command move one document instead of two similar ones.

- Floating objects (charts, images, shapes, slicers, controls) follow their `AnchorMode`: absolute
  stays, move-only follows, move-and-size is re-fitted; a chart's series and source block and a
  control's linked cell are rewritten with the rest.
- PivotTables move their anchor and `last_range`; a range source moves, a table or defined-name
  source keeps its text; a PivotChart link follows a sheet rename. Whole-column insert inside a
  table adds a column named so no other column shares it; delete removes the matching columns.
- Python `xl("…")` literals are rewritten; a deleted or resized reference makes the cached result
  stale, so the cell becomes new code (`#BLOCKED!`) and its spill goes.
- `DocumentImage` records its version; `Op::RestoreStructure` with an image at or after the set is
  refused (`ApplyError::Stale`). Kept file content, `file_id` and `uid` never travel: a receiver
  keeps its own per `SheetKey`.
- `ApplyError::Unsupported` refuses a line edit on a sheet whose kept content draws form controls
  or OLE objects (raw VML anchors) and a Python rewrite that would not fit one cell; the set is not
  applied at all.

Eight conformance cases cover the three anchor modes and the rewritten series, the table column,
the pivot, the growing literal, the blocked cell, the refused rewrite, the kept-controls refusal,
an undo that keeps the receiver's provenance, and a stale image. `crates/model` gains the shared
rule; the crate has 47 tests.

Gate: fork PR `copoka/gridcraft#7` (`gate/adapter-increment5`: this head plus the old-base
`ref_edit.rs` lint fix), `cargo xtask ci`; `agents` still refuses the key, so the fork CI is the gate.
