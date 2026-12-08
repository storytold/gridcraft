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
