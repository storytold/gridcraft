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

## 39. Increment 3: presence and the relay role check — head `f57dcbd4` (2026-12-08, 06:10Z)

`crates/collab-adapter` now carries the presence and role half of the adapter on the same PR #5230
(`collab/adapter-increment1`, base `640fbf22`; head `f57dcbd4`: `9e0b635e` presence and roles,
`d1aa7841` rename-after-undo regression, `f57dcbd4` an owned name on expiry):

- `PresenceKind` / `PresenceValue` are the sheet kinds RFC-0020 names: active sheet, cursor,
  selection and viewport. `Presence` is latest-wins per peer and kind, hands a joining peer the
  others' state, removes a peer on leave and expires it after a caller-supplied TTL tick. It has no
  serde form and never enters a `ChangeSet`, a `DocumentImage` or the document version.
- `Room` is the relay seam: roles and identities come from the session (JWT `sub` / `role`),
  `submit` overwrites the author from the session, a viewer is refused with `ApplyError::Forbidden`
  even when it bypasses `Replica::author`, `revoke` drops writes and presence, and a reserved
  undo/redo op is refused at the relay.
- Eight conformance cases plus a rename-after-undo regression: latest-wins per peer and kind,
  presence leaves the document and version untouched, a viewer is visible but refused, a forged
  author is ignored, revocation, join snapshot, TTL, a reserved op at the relay, and a restored
  formula still following a rename on both replicas. The crate has 34 tests.
- `adapters.md` records increment 3 and its limits (the room is an in-process conformance double;
  it does not assign versions or dedupe replays) and moves commit/reconnect to the next increment.

Gate: fork PR `copoka/gridcraft#5` (`gate/adapter-increment3`, `44f08ff4` = `f57dcbd4` plus the
old-base lint fix), run 47998301020: all ten steps of `cargo xtask ci` passed, 34 adapter tests. `agents` still refuses the key
(`Permission denied`, no `~/.ssh/id_craft_build`, password path refused), so the fork CI is the gate.

Next: commit `.xlsx` round-trip and reconnect catch-up, plus the increment-2 rewrite limits
(floating objects, PivotTables, Python `xl(...)`, `Sheet::preserved`).
