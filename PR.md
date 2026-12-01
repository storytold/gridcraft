# Office add-ins: validated manifests, permissions before mutation, confined panes, and a wider Office.js

**Base:** `sirmmo/gridcraft` `feat/plugin-host` @ `3e325c1`
**Head:** `lallolapalooza/gridcraft` `feat/office-addin-improvements`

This is an **improvement on the existing general add-in support** (PR #1123's branch), not a new
add-in feature. It tightens what the host guarantees and fills the Office.js gaps add-ins hit
most: defined names, tables and range alignment. Collaboration is untouched.

## Prior art and scope

- `storytold/gridcraft#1123` (base) already adds Office add-in manifests as plugins, the
  `office.sync` bridge, task panes in the system web view, and GridCraft's Office.js
  (`crates/office-js`). This PR changes that code; it does not duplicate it.
- Adjacent: plug-in PRs #4486 (GridCraft) and #7021 (WordCraft) established the command
  plug-in/manifest/loader conventions this work builds on; OOXML passthrough already preserves
  `webextensiontaskpanes`/`wetp:taskpanes` parts but nothing runs them; RFC-0023's web runtime is
  the substrate for panes, not an add-in model. Beyond the base PR, no other add-in PR/issue
  exists.
- Out of scope: collaboration (`docs/collab.md`, protocol 2), the dialog API, the unified JSON
  manifest, charts/pivots, table creation, and Excel object events — each stays documented as not
  there.

## Gaps closed

### 1. Manifest validation refused typos that loaded with different rights

`crates/plugin/src/office.rs` before: `<Id>` accepted any short hex-and-dash string;
`<Permissions>` unknown values silently became `Restricted`; a missing `<Hosts>` loaded an add-in
for no app; `<Version>`, `<SourceLocation>`, `<AppDomain>` and `VersionOverrides` type were not
checked; a command whose `resid` didn't resolve was dropped silently.

Now the manifest is refused (with a reason, before it is listed) when:

- `<Id>` is not a GUID in 8-4-4-4-12 form;
- `<Version>` is not two to four dot-separated numbers;
- `<Hosts>` names no host;
- `<Permissions>` is missing or not one of the five schema values — a misspelt permission can no
  longer start a pane with fewer rights than the author intended;
- `<SourceLocation>` or an `<AppDomain>` is not `https://`;
- `<VersionOverrides>` is not `VersionOverridesV1_0`/`V1_1`;
- a `ShowTaskpane` `SourceLocation` resid is absent or undefined, or an `ExecuteFunction` has no
  https `FunctionFile`/`FunctionName`.

A non-https command URL is still dropped rather than failing the whole add-in (the existing test
encoded that policy); the dangling-resid case is now an error.

Tests: `crates/plugin/src/tests.rs` (`foreign_or_broken_office_manifests_are_refused`,
`a_missing_or_unknown_permission_never_loads_as_a_silent_downgrade`).

### 2. A read-only add-in is refused before the workbook is touched

`crates/engine/src/cmd/office.rs` resolved a path (which reads sheet names, the selection, etc.)
before checking the permission, so a `ReadDocument` add-in writing a bad path got
`ItemNotFound` instead of `AccessDenied`. The gate now runs **before resolution**:

- `set` → `need_write` first;
- `call` → `need_write`, except `document.getSelectedData` (`need_read`) and `settings` (always
  the add-in's own);
- `load` → `need_read` unless the root is `settings`.

A refused action still names itself, adds no undo step, and the all-or-nothing batch restores the
workbook snapshot as before (there is no change to roll back, because none was made).

Tests: `crates/engine/src/cmd/office/tests.rs`
(`a_read_only_add_in_is_refused_before_any_part_of_the_batch_touches_the_workbook`,
`a_read_only_add_in_may_read_names_and_tables_but_not_change_them`).

### 3. Task panes stay on the add-in's origin

`apps/gridcraft/src/office_web.rs` injected GridCraft's Office.js into every navigation of a
pane's web view and allowed **any** `https://` navigation, so a page the add-in linked to could
inherit the `Office` object and the add-in's permissions. Navigation is now confined to the
manifest page's origin (default `:443` normalised); anything else opens in the system browser,
`about:blank` stays allowed for function files. The allowed origin follows the pane's URL if it
changes. Tests: `office_web.rs` (`a_pane_stays_on_its_own_origin`,
`only_https_urls_have_a_pane_origin`).

Trade-off: OAuth pages that navigate the pane cross-origin now open in the browser. Add-ins should
use `displayDialogAsync` (still `NotImplemented`) or their own popup until then; documented in
`docs/officejs.md`.

### 4. Office.js: defined names, tables and range alignment

`crates/engine/src/cmd/office.rs` paths and `crates/office-js/src/js.rs` proxies add:

| Object | Read | Write |
|---|---|---|
| `Workbook.names` / `NamedItemCollection` | `getItem(name)`, `items`, `name`, `formula`, `scope`, `visible`, `comment` | `add(name, formula, comment?)`, `formula`, `delete()` |
| `Worksheet.tables` / `TableCollection` | `getItem(nameOrIndex)`, `getItemAt`, `items` | — |
| `Table` | `name`, `rangeAddress`, `showHeaders`, `showTotals`, `columns` (`{name, index}`), `getRange()`, `getHeaderRowRange()`, `getDataBodyRange()`, `getTotalRowRange()` | `name` (rename) |
| `Range.format` | `horizontalAlignment`, `verticalAlignment`, `wrapText` | same |

These are the ExcelApi 1.3/1.4 objects the requirement table already claimed to report; the
missing pieces answered `NotImplemented` before. Alignment reads and writes go through
`home.formatCells`, so no new engine command exists for the bridge's sake. Table creation
(`tables.add`) and deletion are still out; reading tables, their columns and all three row ranges,
and renaming them, work.

Tests: `crates/engine/src/cmd/office/tests.rs`
(`defined_names_and_tables_are_read_and_changed_through_the_bridge`,
`range_alignment_and_wrap_are_read_and_written`) and the wasm test
`names_tables_and_alignment_are_office_objects` in `crates/office-js/src/js/tests.rs`.

### 5. A truncated sync answer fails instead of half-applying

`crates/office-js/src/core.rs` filled whichever loads appeared in a reply and silently skipped the
rest. `Pending` now records the batch size; an answer whose `results` length differs is
`GeneralException` naming both counts. Test: `a_truncated_answer_is_an_error_not_a_half_filled_batch`.

## Verification

Run from the repository root on the head commit:

```
cargo test -p gridcraft-plugin --lib office
# 7 passed (includes the new validation cases)

cargo test -p gridcraft-engine --lib cmd::office
# 12 passed (11 bridge tests + the colour table)

cargo test -p gridcraft-office-js --lib
# 6 passed (core batching; the wasm proxies need wasm-bindgen-test-runner)

cargo check -p gridcraft-office-js --target wasm32-unknown-unknown
# the proxy additions compile

cargo test -p gridcraft --bin gridcraft office_web
# 4 passed on Windows (origin rules + the existing base64/windows-host helpers; `office_web` filter)
```

The wasm test suite (`crates/office-js/src/js/tests.rs`) needs `wasm-bindgen-test-runner`, which is
not installed here; the new wasm test is written but **not run**, and the wasm compile check is the
gate for that file. No browser or Microsoft sample run is claimed.

## Files

- `crates/plugin/src/office.rs`, `crates/plugin/src/tests.rs` — manifest validation.
- `crates/engine/src/cmd/office.rs`, `crates/engine/src/cmd/office/tests.rs` — permission order,
  names/tables/alignment, tests.
- `crates/office-js/src/js.rs`, `crates/office-js/src/core.rs`,
  `crates/office-js/src/js/tests.rs` — proxies, answer validation, tests.
- `apps/gridcraft/src/office_web.rs` — pane origin confinement + tests.
- `docs/officejs.md` — manifest rules, names/tables/alignment, origin confinement, sync error
  semantics, revision history.
- `PR.md`.

## Review notes

- Start with `crates/engine/src/cmd/office.rs::run_action` (the gate order), then `resolve`
  (`Names`/`Tables`/`Table` paths) and `load`/`set` for them.
- `crates/plugin/src/office.rs::parse_manifest` is now strictly validating; `controls` returns
  `Result` so a dangling command resource fails the load.
- The origin rule is deliberately stricter than "any https": an add-in that relies on cross-origin
  navigation in the pane should be checked against `office-samples` before merge.
- `Table.columns` exposes plain `{name, index}` objects (no further loads); worth revisiting if a
  sample needs `TableColumn` behaviour.
