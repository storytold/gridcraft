# VBA beta verification — 2026-12-27

This community checkpoint remains a draft pending maintainer agreement on ownership,
review boundaries and the shared-library integration. AI assistance was used. The implementation extends the original projects;
their authorship, licences and notices are retained.

## Corrections

- Explicit self-recursive Function/Property Get calls resolve the current procedure
  instead of indexing its local result slot. Bare-name reads and result assignments
  retain their existing meaning.
- The workbook host exposes the worksheet's current zero-based position; the runtime
  validates the response and exposes a one-based Index.
- Successful worksheet deletion tombstones the runtime reference using the host sheet
  UID. A new sheet with the same name obtains a distinct reference. Retained worksheet
  and range references cannot silently bind to the replacement, including after a
  checkpoint and another macro run. Failed deletion leaves the reference intact.

The synthetic regression inputs are original contributor code under MIT OR Apache-2.0.
They live inline in the existing test modules; no proprietary application was operated
or proprietary installation read to implement these changes.

## Historical verification of the corrected sources on 2026-12-27

Executed locally on Linux with Rust 1.100.1 and the matching rebuilt shared runtime:

| Command / selection | Result |
| --- | --- |
| craft-vba tests | 345 library tests and 14 process integration tests passed |
| craft-vba-bridge tests | 30 passed |
| Full gridcraft-engine library | 1,614 passed; 3 pre-existing ignores |
| Live VBA group within the engine | 138 passed with resources required |
| Original 118-check battery, twice in one session | 118/118 passed on each run; zero failures |
| Shared runtime/bridge all-target Clippy | Passed with warnings denied |
| Formatting | Applied to the affected workspaces |

Internal live cases belong to the outer group and must not be added to outer counts.
The three old ignore markers are two subprocess helper entrypoints and an opt-in
measurement, unchanged by these fixes. No new ignore or lint allowance was added.
Cargo still prints existing workspace/unused-patch warnings.

Regression names:
- explicit_recursive_calls_keep_each_function_result_slot
- live_worksheet_index_and_recreated_identity_across_runs

Earlier recorded reproductions failed with recursion error 13, missing position
error 1004, and worksheet identity mismatch on repeat execution. The new regressions
pass on the corrected sources. The earlier complete local CI run applies to GridCraft
6783e8387524967f88dce8bd3bff9f9e7bf33632 with craft-libs
846ab864cf3573a6907a20f703a34312b0423836; it was not a GitHub Actions run and was
not repeated in full after these fixes.

## Available subset

The beta supports the documented language/procedure/type/control-flow subset,
hosted workbook/worksheet/range operations, calculation, supported worksheet
functions, bounded file operations, synthetic forms/events, debugging and selected
tables, charts and pivot operations. See vba-community-status.md and each feature's
contract for limits. Tests cover selected behaviours, not arbitrary workbooks.

## Remaining gates and gaps

- Review and merge the shared wrappers, bridge/runtime, workbook host, workbench,
  documentation, CI and translation proposals in an agreed sequence.
- Replace staging sibling paths with an accepted single craft-libs revision in a
  separate integration change. Current paths are deliberate review setup and need
  sibling checkouts; an unmerged dependency is not presented as upstream release.
- GitHub CI results for the submitted heads remain pending. CI setup is separate.
- Native Windows acceptance of the corrected sources, Excel interoperability,
  external COM/ADO providers, SAFEARRAY/ByRef/BSTR behaviour and printer drivers.
  The user reported that an earlier Windows portable build opened after the supplied
  TaskDialog manifest correction; this does not validate these new binaries.
- Real FRM/FRX/XLSM corpus acceptance, platform graphical/keyboard/screen-reader checks.
- Partial VBA/Excel compatibility: remaining financial functions, conditional
  compilation, regional/Unicode cases, UDF registration/Evaluate, advanced
  charts/pivots/forms, data refresh and external event sources.
- External-folder source synchronization/file watching/conflict handling is pending.
- Process isolation is not an OS sandbox. Agent-origin requests may inspect/edit
  source but cannot enable/run VBA or grant file/database/COM capabilities.

The publication includes architecture review branches; creating or linking them
does not imply maintainer approval or completion of all review requests.

## Later declaration/documentation-only maintenance

The corrected shared runtime was at 7114d12881cb2abe93f72beb6fbf839ad9096369;
the paired GridCraft regression record is anchored by integration checkpoint
1dbde08a6e61750aaf90871a8cd35dbb0d57a623. Commit
e413434546f01d92112d3566e1b0a9617f2b2134 then resolved the two engine/snapshot
conflicts by relocating VbaPrintJob without changing its bytes and adjusting
English help. Repository rustfmt and real three-way merges against upstream
d9eafe113e208b201d84011b4f2a1b250763a7cf passed for that maintenance; runtime/
Windows suites were not repeated.

The documentation-only commit that followed changed no executable code or tests. It corrects publication/dependency/editor history and links this record;
it does not turn earlier results into fresh full-suite or remote CI acceptance.

## Follow-up review and local verification on 2026-12-28

The [shared bridge](https://github.com/storytold/craft-libs/pull/12267) and
[interpreter](https://github.com/storytold/craft-libs/pull/12268) now have
separate upstream drafts. The wrapper and translation branches were updated to
resolve their then-current base conflicts. Mergeability can change with the base.

The [staged build](vba-shared-migration.md) combines the wrapper, bridge and runtime.
The upstream proposals need joint integration before an app dependency update.
These local checks do not certify the full upstream workspace, a clean standalone
GridCraft checkout, native Windows, Excel or remote CI.

The host checks the modify password separately from package decryption. Use
`ReadOnly:=True` to open a reserved workbook without granting write access.
Selected calculation rejects multiple areas. Captured VBA print jobs keep their
original settings. Use a new job to change them.

The original import added six clock lint allowances. The current bridge dropped
four redundant ones after the unused allowance was removed. The SQLite provider
now uses GridCraft's existing native macro stopwatch, retaining its elapsed-time
deadline and operation budget. This removes the last of the six. See the
[review map](vba-review-followup.md#where-to-review-the-follow-up).

### Local Linux checks

Rust 1.100.1 with Cargo's locked dependency resolution. The matching staged
runtime, bridge, Windows wrapper source, workspace manifest and lockfile were
compared with the [combined staging revision](https://github.com/Matheus-TestUser1/craft-libs/tree/558d543ab72ecfa1819c66ddd4603f57f1db6a81).
The later wrapper registration change for the upstream print module is outside
that build. The Windows-only code was not executed.

| Selection | Result |
| --- | --- |
| Shared interpreter and bridge | 345 library, 14 process and 30 bridge tests passed with zero ignored |
| Shared interpreter and bridge Clippy | All targets passed with warnings denied |
| gridcraft-engine library | 1,624 passed, zero failed and three pre-existing ignores |
| Live engine group, included in that total | 138 passed, zero ignored with resources required |
| gridcraft-cli library, commands::tests | 2 passed |
| UI selections before the stopwatch and Unix account follow-ups | 55 passed across vba_ui and app::quit, plus 4 print tests |
| Live UI group, included in the 55 | 24 passed, zero ignored with resources required |

The full engine run includes the effective-UID registry regression and the
workbook grant tests for missing, wrong and matching modification passwords and
explicit read-only access. The three ignores are two subprocess entry points
invoked by their parent tests and an opt-in pivot measurement. Existing Cargo
manifest and unused-patch warnings remain. A CLI run queued with a stale
manifest failed to resolve rustix during the Unix change. The fresh locked run
above includes the direct Unix dependency and passed.

To repeat the final engine and CLI selections, first follow the
[staged build](vba-shared-migration.md#staged-build-reproduction) and
[required resource setup](vba-test-resources.md). Use the matching interpreter,
synthetic broker and fixtures. Leave the inner filter unset.

```sh
cargo test --config 'profile.test.package.gridcraft-engine.opt-level=0' --locked -p gridcraft-engine --lib -- --nocapture --test-threads=3
cargo test --config 'profile.test.package.gridcraft-engine.opt-level=0' --locked -p gridcraft-cli --lib commands::tests -- --test-threads=2
```

Counts for nested cases overlap with the outer selections. The UI checks used a
Linux test harness. Neither real printer output nor Windows UI behavior was tested.
