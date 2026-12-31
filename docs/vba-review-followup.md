# VBA integration review follow-up

Updated 2026-12-30. [GridCraft #5892](https://github.com/storytold/gridcraft/pull/5892),
[review index](https://github.com/Matheus-TestUser1/gridcraft/pull/6),
[RFC-0158](https://github.com/storytold/craft-contrib/pull/158),
[wrappers](https://github.com/storytold/craft-libs/pull/12224),
[bridge #12267](https://github.com/storytold/craft-libs/pull/12267),
[runtime #12268](https://github.com/storytold/craft-libs/pull/12268),
[CI](https://github.com/storytold/gridcraft/pull/6030) and
[translations](https://github.com/storytold/craft-i18n/pull/1081) are published draft proposals.
Source publication is not maintainer approval, completed review, successful
integrated CI or an RFC comment-period start. The standalone
[craft-vba #4](https://github.com/sirmmo/craft-vba/pull/4) is a compatibility launcher.

## Native clock lint exemptions

The original import added six `clippy::disallowed_methods` allowances.
The unused one on `send` was removed. The shared bridge proposal and matching
staging checkout also drop the four on `timed`, `request_command`, `receive`
and `Client::request`. The craft-libs lint configuration permits these native
deadline checks. Execution, cancellation and broker timeout budgets still apply.

SQLite now uses the existing `macros::run::Stopwatch` in GridCraft.
It reads the same monotonic elapsed duration for the query deadline and keeps
the progress callback and instruction limit. The provider is excluded from
WebAssembly. This removes the sixth new allowance and the engine's direct
web-time dependency. The pre-existing native stopwatch guard stays in place.
Earlier review snapshots retain their historical allowances.

## Resource-aware execution and CI

The engine group has 139 live VBA cases and the UI group has 25.
Existing assertions are retained in resource-aware
libtest-mimic groups. Missing optional resources produce skips with reasons;
GRIDCRAFT_VBA_REQUIRED=1 makes missing resources fail. A configured runtime with
wrong protocol/results is a failure, not a skip. See
[the resource contract](vba-test-resources.md).

The separate CI proposal builds the matching runtime from the same craft-libs
source as the bridge, supplies broker/fixture paths, enables required mode and
clears the inner filter. A job on a tree without the feature reports that absence;
it is not evidence of VBA execution. The feature branch changes no workflow file.
Successful integrated remote CI still requires accepted dependency integration.

Windows scripting, already-running Excel and disposable OLE-file cases have their
own optional/required flags. Unavailable optional resources skip visibly; required
ones fail. Linux synthetic-broker tests and cross-builds do not establish native
Windows/Excel acceptance. Two engine ignores are subprocess fixtures invoked by
parent tests; the third is a pre-existing opt-in measurement. They are not newly
omitted live VBA cases.

## Current SDK boundary and provenance

The active copied SDK and Git SDK fork routes are removed. WinSafe is original
crates.io 0.0.29; only added regional/file-lock/bounded OLE helpers are proposed in
craft-libs' existing craft-win32 boundary. Native blocks have SAFETY contracts;
application/runtime/bridge crates forbid unsafe. Former patch/manifest records are
archived under docs/history/winsafe-fork, not selected dependencies or required
current build steps. The archived migration audit describes its historical stage.

Original synthetic fixtures/macros, generators, inputs, hashes, attribution and
licence notices are retained. The provenance manifest records regeneration inputs;
generated CFB directory/project fields are identified. Matching payload streams
do not imply bit-identical generated containers.

## UI, protocol and agent policy

Portuguese/Japanese additions are submitted separately in craft-i18n; new app text
uses translation helpers with English fallback. Catalog integration remains pending.
Standard widgets and translated labels do not certify platform accessibility.
Current capability checks use documentEvents 2, debugger 4, UserForms 14 and runtime
checkpoint 22; earlier milestone numbers are historical.

AI-origin requests may inspect/edit source but cannot enable/run VBA, drive
execution/debugger events or grant file/database/COM capabilities. Automatic VBA
events are suppressed for those edits. Normal user consent is separate. Process
isolation is not an OS sandbox; workbook rollback does not undo external effects.

## Where to review the follow-up

The [inline discussion](https://github.com/storytold/gridcraft/pull/5892/files)
covers both the original import and later corrections. These entries describe
changes for review. Reviewers still decide whether each thread can close.

| Topic | Implementation and limits |
| --- | --- |
| Calculation and sheet edits | [Selected recalculation](../crates/calc/src/recalc.rs) retains circular status. A VBA calculation of multiple areas is rejected. [Filtering](../crates/engine/src/cmd/data/filter.rs) targets the requested sheet. [Validation](../crates/engine/src/cmd/data/validation.rs) can report invalid data even with alerts hidden. |
| Workbook access | [Workbooks.Open](../crates/engine/src/cmd/vba/books.rs) checks write reservations separately from package access. [Queued file output](../crates/engine/src/cmd/vba/workbook.rs) rechecks authority. [File events](../crates/engine/src/cmd/file.rs) respect the agent origin. |
| Ranges, tables and sheet transfers | [Change events](../crates/engine/src/cmd/vba/events.rs) track written cells. [SpecialCells](../crates/engine/src/cmd/vba/range_query.rs) includes blank validation ranges. [Table resize](../crates/engine/src/cmd/vba/tables.rs) preserves headers and remaps filters. [Transfers](../crates/engine/src/cmd/vba/transfers.rs) guard incoming references before clearing or moving cells. |
| Styles and charts | [Cross-workbook paste](../crates/engine/src/cmd/edit/paste_special.rs) resolves source palette colors. [XLSX output](../crates/xlsx/src/styles.rs) avoids duplicate palettes. Copied charts receive fresh identities. |
| Files and providers | [File locks](vba-file-locks-v48.md) document cooperative limits. [SQLite](../crates/engine/src/vba/ado/sqlite.rs) bounds results and uses the existing native stopwatch. [COM](../apps/com-broker/src/windows.rs) allows calls on an existing object at the object limit. Windows execution remains unverified. |
| Editor and application | [Editor](../crates/ui-egui/src/vba_ui/editor.rs) uses stable tab keys for confirmations and limits imports to regular files. [Recovery](../crates/ui-egui/src/vba_ui/editor/recovery.rs) handles closed tabs. [Quit](../crates/ui-egui/src/app/quit.rs) rechecks workbook state after events. [Print preview](../crates/ui-egui/src/backstage/print.rs) preserves captured jobs. |

## December 30 corrections

Checking readiness leaves extra workbook windows open. Dismissing the save
prompt clears close approval so the next attempt runs BeforeClose again.
Print preview honors the selected printer and copy count while direct jobs
use the macro's overrides. Queued saves compare the destination directory
with the retained handle before and after writing.

Table row edits keep the owned filter aligned. Shrinking a filtered table
releases obsolete hidden rows while retaining rows excluded by other filters.
Automatic growth invalidates stale positional references. Format Painter
resolves indexed colors against the source palette. Typed input skips hidden
validation alerts, and disabled events bypass change target construction.

The [host regressions](../crates/engine/src/cmd/vba/tests/review_5892.rs)
use synthetic workbooks created in memory. To repeat the new live cases,
configure [the required resources](vba-test-resources.md) and set
`GRIDCRAFT_VBA_TEST_FILTER=review_5892` for both live groups.

On Linux the unfiltered required run passed all 139 host and 25 UI cases
with the synthetic broker and form fixtures. The engine and UI library
tests, shared runtime and bridge tests, Clippy, desktop and CLI builds,
broker build, layers, assets, translation report and parity generation
passed locally. The WebAssembly target was unavailable during that run.

### Follow-up on shared rows and WebAssembly

Reapplying or clearing one table's filter now keeps rows hidden when a
neighboring table excludes them. The regression covers resize, column
insertion, a table style option, ApplyFilter and ShowAllData on two
side-by-side tables. The engine library run passed 1,632 tests on Linux,
including the required live group with all 139 cases passing.

The engine's portable tests build with
`cargo check --locked -p gridcraft-engine --tests --target wasm32-unknown-unknown`.
That check completed with warnings. It checks compilation only. The process
runner and workbook print queue still require a native target.

## Verification and remaining decisions

Use [the corrected-source verification record](vba-verification-2026-12-27.md).
Earlier grouping/SDK runs are historical, not additional unique tests or newer
acceptance. The shared tests were repeated after the bridge lint cleanup.

The runtime/bridge are staged in sibling craft-libs crates; workbook policy,
commands, UI and broker remain in GridCraft. A separate integration must replace
staging paths with one accepted shared-library dependency selection. Source moves
and behavior fixes remain separate review units; fork stages are not all upstream.

Still open: RFC/split/dependency agreement, integrated remote CI, corrected native Windows/Excel/COM/
ADO/printer and real-file/UI/accessibility acceptance. Keep #5892 draft. #1143 is the
umbrella issue; #1123 is the broader add-in route and #3332/#3333/#3334 are read-only
proposals. This contribution does not supersede them or complete all of #1143.
