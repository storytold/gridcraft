# Native VBA test resources

The normal engine/UI unit-test binaries run the live cases through two
resource-aware groups, `live_vba_runtime_regressions`, with 139 host cases and 25 UI
cases. The individual cases retain their original bodies and assertions. The
groups use libtest-mimic 0.8.2 to report an actual runtime skip with its reason;
an unavailable case does not return an empty successful result. A failure in an
inner case fails its outer group. Group totals and individual case totals are
separate and must not be added as unique test counts.

This grouping keeps the existing private host/editor fixtures inside their unit
test modules. It adds no production testing API, duplicate crate-root test
target, permanent `#[ignore]`, or lint allowance.

## Optional local runs

```sh
cargo test --locked -p gridcraft-engine --lib cmd::vba::tests::
cargo test --locked -p gridcraft-ui-egui --lib vba_ui::
```

Without `GRIDCRAFT_TEST_VBA`, the live cases are listed as ignored with
`GRIDCRAFT_TEST_VBA is unset or empty`. A missing path or non-executable native
file likewise reports why the runtime is unavailable. The portable unit tests
still execute. Checking is done when each case runs: changing the environment
does not require recompilation.

With a matching interpreter in `GRIDCRAFT_TEST_VBA`, the live cases execute.
Only cases needing an unavailable additional resource skip:

| Variable | Resource |
| --- | --- |
| `GRIDCRAFT_TEST_COM_BROKER` | Synthetic broker executable built from `apps/com-broker/examples/test_broker.rs` |
| `GRIDCRAFT_TEST_NATIVE_PROJECT` | `validation/v33/fixtures/native.bin` |
| `GRIDCRAFT_TEST_UNSUPPORTED_PROJECT` | `validation/v33/fixtures/unsupported.bin` |
| `GRIDCRAFT_TEST_FRM_FRX_DIR` | Directory containing the synthetic `NativeContainer.frm` and `.frx` |

Missing resources skip only their own cases. A configured interpreter that starts
but rejects the protocol or produces wrong results is a test failure, not a skip.
UI render cases also need the native graphics setup used by the existing UI
tests. Runtime availability alone does not establish graphics/platform support.

## Required runs and CI

`GRIDCRAFT_VBA_REQUIRED` has this contract:

| Value | Behavior |
| --- | --- |
| Unset or empty | Missing runtime/fixture resources skip the affected cases, with reasons |
| `1` | Missing resources fail the affected cases and their outer group |
| Any other value | Invalid configuration; the group fails |

```sh
GRIDCRAFT_VBA_REQUIRED=1 cargo test --locked -p gridcraft-engine --lib live_vba_runtime_regressions
GRIDCRAFT_VBA_REQUIRED=1 cargo test --locked -p gridcraft-ui-egui --lib live_vba_runtime_regressions
```

Those commands require the matching interpreter and the fixture variables above.
The separate CI proposal's setup script builds the matching runtime from the same
craft-libs source as the bridge,
builds the synthetic broker, defines all fixture paths, exports
`GRIDCRAFT_VBA_REQUIRED=1` and clears `GRIDCRAFT_VBA_TEST_FILTER`. Its Windows
acceptance script also sets required mode explicitly. The feature PR still
changes no `.github/workflows/` files; local runs do not establish an approved
GitHub Actions result.

To focus a live case locally, select the outer group and filter its individual
cases explicitly, for example:

```sh
GRIDCRAFT_VBA_TEST_FILTER=language_v63 cargo test --locked -p gridcraft-engine --lib live_vba_runtime_regressions
```

In required mode, a filter that selects no case fails instead of claiming that
the live suite passed. The ordinary outer harness's `--ignored` is unnecessary:
the group always participates in normal test runs, and resource skips are
decided by its inner runner.
