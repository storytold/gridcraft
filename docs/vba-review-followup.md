# VBA integration review follow-up

Updated 2026-12-27. [GridCraft #5892](https://github.com/storytold/gridcraft/pull/5892),
[review index](https://github.com/Matheus-TestUser1/gridcraft/pull/6),
[RFC-0158](https://github.com/storytold/craft-contrib/pull/158),
[wrappers](https://github.com/storytold/craft-libs/pull/12224),
[CI](https://github.com/storytold/gridcraft/pull/6030) and
[translations](https://github.com/storytold/craft-i18n/pull/1081) are published draft proposals.
Source publication is not maintainer approval, completed review, successful
integrated CI or an RFC comment-period start. The standalone
[craft-vba #4](https://github.com/sirmmo/craft-vba/pull/4) is a compatibility launcher.

## Native clock lint exemptions

The previous PR description's statement that no lint allowance was added was
incorrect for the complete foundation import. It introduced six
`clippy::disallowed_methods` allowances. The unused allowance on `send` has been
removed. Five existing native-only allowances remain:

| Location | Why the monotonic clock is used |
| --- | --- |
| `vba-bridge/process.rs::timed` | Remaining execution budget while polling cancellation |
| `vba-bridge/process.rs::request_command` | One shared deadline across reads/writes, excluding explicit UI/debug waits |
| `vba-bridge/automation_process.rs::receive` | Bound blocked broker I/O by the same request deadline |
| `vba-bridge/automation_process.rs::Client::request` | Start the two-second deadline before either broker I/O direction |
| `engine/vba/ado/sqlite.rs::open` | Monotonic origin for SQLite's progress-handler work/time budget |

These modules are excluded from WASM. The allowances do not waive subprocess,
frame, cancellation or SQLite budgets. `web-time` and `instant` were each tried;
both resolve to `std::time::Instant` on native targets and fail the same lint.
Those experiments were reverted. No replacement dependency or new allowance is
being proposed. Maintainers still need to accept these scoped native exemptions
or approve a shared clock API; this is not described as a resolved policy decision.

## Resource-aware execution and CI

The current engine group has 138 live VBA cases (the earlier group had 137);
the UI group has 24 cases. Existing assertions are retained in resource-aware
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

## Verification and remaining decisions

Use [the corrected-source verification record](vba-verification-2026-12-27.md).
Earlier grouping/SDK runs are historical, not additional unique tests or newer
acceptance. No runtime test was rerun for this documentation update.

The runtime/bridge are staged in sibling craft-libs crates; workbook policy,
commands, UI and broker remain in GridCraft. A separate integration must replace
staging paths with one accepted shared-library dependency selection. Source moves
and behavior fixes remain separate review units; fork stages are not all upstream.

Still open: RFC/split/dependency agreement, the five native-clock exception decisions,
companion base conflicts, integrated remote CI, corrected native Windows/Excel/COM/
ADO/printer and real-file/UI/accessibility acceptance. Keep #5892 draft. #1143 is the
umbrella issue; #1123 is the broader add-in route and #3332/#3333/#3334 are read-only
proposals. This contribution does not supersede them or complete all of #1143.
