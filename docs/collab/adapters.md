# Adapter plan — preliminary until the `craft-libs` contracts land

This page is **preliminary**: the live-collaboration contracts (`craft-libs` session, presence,
`Texts`, commit) are not merged, so nothing here is pinned and the app does not name a contract
revision. It records the first app-side increment and how the closed `#3613` branch maps onto the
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
| per-actor history | cell-only sets are inverted from exact cell snapshots; a cell's picture travels with its snapshot, and a formula's or Python cell's cached result is not part of the comparison. An undo is a new ordered change set and is refused when a peer changed — or wrote and then reverted — one of its cells; any remote write clears the redo stack. Structural sets, local or remote, are not undoable yet and start a new history. |

Scale in this increment: 5 conformance scenarios (two replicas converge on cells and formulas; a
structural command lands on both; a viewer is refused locally and still receives; undo reverses
only its actor's step; redo puts the step back on every replica) plus merge, add-sheet, replay,
version-gap, undo-conflict and wire-round-trip cases.

Not in this increment, on purpose: row/column insert and delete, sheet delete/move, presence,
roles beyond the local viewer gate, commit to `.xlsx`, snapshots and reconnect. Those need the
session surface below, not a local protocol fork. Three local limits to know while reading the
tests: typed dates do not apply their automatic number format yet (the value is right, the cell
format is not), a bare number typed into a percentage-formatted cell is stored as-is instead of
being divided by 100 the way the app's formula-bar rule does, and volatile functions (`NOW`,
`RAND`) are evaluated by each replica, so their results need to travel in the ordered set before
they can be asserted across replicas.

## Contract surfaces this adapter must meet

1. **Session.** Ordered submission with opaque scope locks; `crdt.*` passthrough. `ChangeSet` is
   the ordered payload this crate applies; the transport, leases and version assignment stay
   behind the contract trait.
2. **Presence.** Ephemeral latest-wins per peer and kind, never in the document. Not in increment 1;
   `SheetKey` is the identity presence will carry.
3. **Text.** `Texts` behind the engine; `craft-crdt` only through the differential oracle. This
   crate has no text path, so it neither replaces nor duplicates `Texts`.
4. **Commit and roles.** Save stays the app's `.xlsx` path. The viewer gate here is local and
   authoritative-server enforcement still comes with the contracts; commit round-trip is a later
   increment.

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
2. Row/column insert/delete, sheet delete/move, and the structural-undo image they need.
3. Presence and the server-side role check; then per-user history moves into the session.
4. Commit `.xlsx` round-trip and reconnect catch-up against the same conformance set.
