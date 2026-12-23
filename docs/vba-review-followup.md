# VBA integration review follow-up

Prepared locally in response to the review on GridCraft #5892. That PR is already
a draft. The pinned WinSafe SDK branch and the approved craft-vba follow-up
commits are published. GridCraft, CI, scoped claim and RFC remain local pending
authorization.
No new PR or comment was posted. Local test evidence is not a GitHub Actions run.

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

## Test execution

All 137 live VBA host cases and all 24 live UI cases run through resource-aware
libtest-mimic groups in the existing unit-test binaries. Their original bodies
and assertions are retained; there are no permanent ignore attributes on these
cases. Without a runtime, each affected case reports an actual skip with a reason.
`GRIDCRAFT_VBA_REQUIRED=1` turns unavailable resources into test failures; unset or
empty is optional, and other values are invalid. The CI proposal exports required
mode and all resource paths. See [the resource contract](vba-test-resources.md).

The four genuinely optional Windows COM acceptance cases retain their original
assertions in `apps/com-broker/tests/windows/cases.rs`. A libtest-mimic harness
lists unavailable resources and their reasons as actual skips. Each of
`GRIDCRAFT_WINDOWS_COM_REQUIRED`, `GRIDCRAFT_EXCEL_REQUIRED` and
`GRIDCRAFT_COM_FILE_REQUIRED` accepts only unset/empty or `1`; required but missing
resources fail setup. `--include-ignored` invokes the real test bodies, never a
successful placeholder. The existing running Excel flag is
`GRIDCRAFT_TEST_RUNNING_EXCEL=1`; no test starts Excel just to detect availability.

The CI proposal is a separate local change: the existing shared gate gets a
`setup-command` that builds the exact paired runtime revision, the synthetic
broker and fixture environment. It also runs the checksum/patch verifier. It can
land before the feature because setup does nothing on a tree without the bridge.
The feature branch changes no `.github/workflows/` file. The CI proposal must be
accepted and the pinned SDK/runtime commits published before remote CI can prove
this integration. Local setup/test evidence is not a successful GitHub check.

The two `#[ignore]` child entrypoints in `vba/files/range_tests.rs` and
`regression_tests.rs` are subprocess fixtures. Their ordinary parent tests
explicitly invoke them with `--ignored --exact`; they are exercised by CI, not
excluded coverage cases. The third remaining engine ignore marker predates this
integration.

## Provenance and SDK safety

The copied SDK is removed from both applications. Its complete ten-file extension
is a separately pinned MIT SDK fork. The review follow-up adds only `SAFETY`
comments to its existing native blocks and guards. Application crates retain
`unsafe_code = "forbid"`; no vendored application exception is being introduced.
`tools/check-winsafe.py` verifies the recorded archive checksum, every source file,
the modified-file list, licence/manifest and complete patch reconstruction.

The binary fixture manifest in `validation/v33/fixtures/provenance.json` records
the exact public generator commit, URLs, generator/file hashes, licence and input
arguments. Regeneration matches all form/module/dir streams. CFB directory data,
project IDs and generated PROJECT descriptor fields vary and are identified as
such; the comparison does not claim bit-identical generated containers.
Attribution now includes the fixtures, all original macros and v55/v57/v59-v63
inputs, preserves MIT notices and fixes the misplaced Arabic-font paragraph.

## UI and protocol text

The new pt-BR/Japanese translations have been removed from the app's local
catalogs and prepared separately as craft-i18n TSV changes. Existing shared
translations were retained for already-present keys. Updating GridCraft's
translation runtime/catalog pin is a separate integration decision; untranslated
new keys fall back to English in the meantime.

The named security/form/execution labels use `Language::tr`, while workbook/form
content is left as document text. Standard widgets, focus handling and roles are
unchanged. This does not certify platform screen-reader behaviour.
Current installation headers and the checkpoint refusal diagnostic say 22;
historical protocol numbers remain explicitly historical.

## Earlier local verification, before resource-aware grouping

| Selection | Local result |
| --- | --- |
| Entire engine library with required resources | 1,747 passed; two subprocess-only helper entrypoints plus one pre-existing opt-in marker ignored by direct selection |
| Live VBA host selection, ordinary invocation | 165 passed; zero ignored |
| Full VBA UI selection with required interpreter | 75 passed; zero ignored |
| Bridge tests | 30 passed |
| Optional Windows acceptance on Linux | Four listed skips, each with a reason; invalid/missing required-mode resources rejected |
| Paired runtime | 343 unit plus 14 process tests passed |
| Windows cross-compilation | Bridge, broker and runtime all-target checks passed against the SDK safety-comment revision |
| SDK provenance | Both projects passed; the old incomplete patch is rejected |
| Fixture regeneration | All payload streams matched after the documented generated-field comparison |
| Selected pt-BR/Japanese catalog checkout | 19 locale-checker tests passed |
| Bridge/broker clippy | Scoped all-target `-D warnings` passed with the five disclosed native clock allowances |
| Formatting, layers and asset attribution | Passed |

Selections overlap. These results are local. The proposed Linux/Windows GitHub
jobs have not run. The exact SDK and paired runtime pins are now public; the CI change remains
unpublished pending user approval. Native Windows/Excel/COM execution, platform assistive
technology, full-workspace clippy and the full CI entry point were not run here.
The enabled UI suite first exposed an asynchronous debugger-test assumption:
three UI frames did not guarantee the renewed inspect RPC had paused again. The
existing bounded pause-state wait now handles both frame selections; assertions
were retained and the selected-frame-zero assertion was added. The final UI
selection passed all 75 cases. Platform assistive-technology acceptance remains open.

## Tracking and architecture

The appropriate existing umbrella issue is #1143, not a newly invented issue
number or the numbered item 21 in gaps.md. The proposed description says
`Part of #1143`, scoped to this community extension. #1123 supplies the broader
add-in infrastructure and original external craft-vba route; this work extends
that runtime and adds a bounded host/object/workbench subset. It does not claim
to replace #1123 or the separate read-only reader proposals #3332/#3333/#3334.

Before new upstream PRs, contributors/maintainers need to agree which integration
owns the reusable bridge, project reader, editor and runtime. In particular,
`vba-bridge` is a candidate craft-libs crate, not a settled app-local library.
The local RFC draft covers ownership, release/version pinning, split sequencing,
the native-clock policy and confined-automation policy. Its status is proposed.
#5892 is already a draft and stays that way while the architecture and split
remain open. Posting the scoped claim, opening an RFC/child PR or pushing
GridCraft still requires the user's approval. The separately approved craft-vba
push did not open any PR or post any comment.
