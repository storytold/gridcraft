# VBA integration setup and historical v58 scope

The original v58 import is a historical milestone, extended by v59–v63 and later
shared-library/policy and regression fixes. Its missing-MCP-delete and copied-SDK
statements are not current status. See [the inventory](vba-community-status.md)
and [current staging setup](vba-shared-migration.md).

## Current review layout

GridCraft keeps workbook policy/commands, editor/forms/debugger UI and COM broker.
Reusable runtime/bridge and added safe Windows APIs are proposed in sibling
craft-libs crates. Standalone craft-vba is a launcher/re-export proposal. WinSafe
is original crates.io 0.0.29; former fork metadata is archived, not selected.
Matching sibling checkouts remain required until final dependency integration.

Sources and companions are published drafts, not approved releases. Current checks
require documentEvents 2, debugger 4, UserForms 14 and checkpoint 22. Use the review
index linked from the inventory for exact stages; historical counts are not fresh runs.

## Reproduction

The recorded toolchain is Rust 1.100.1. Follow the shared staging build commands;
set GRIDCRAFT_VBA_EXECUTABLE to the matching absolute native interpreter path and
GRIDCRAFT_TEST_VBA for tests. Opened workbooks require normal user consent;
AI-origin VBA execution/grants are refused. Save XLSM to persist supported projects.

Fixture paths, required flags, filters and test commands are in
[vba-test-resources.md](vba-test-resources.md). Original synthetic inputs remain in
validation and examples/vba. With those resources configured, run the v58
cases in the Portuguese locale through the host's live test group.

```sh
GRIDCRAFT_VBA_LOCALE=pt-BR GRIDCRAFT_VBA_REQUIRED=1 GRIDCRAFT_VBA_TEST_FILTER=advanced_v58 cargo test --locked -p gridcraft-engine --lib live_vba_runtime_regressions -- --nocapture
```

## Evidence and acceptance

The v58 import carried existing language/runtime, object adapters, forms/editor,
files/ADO/COM, conditional formats and shapes. Its audit is historical: later work
added module deletion, calculation modes, selected worksheet functions, Date
literals and targeted UTF-16/byte corrections. Use
[the corrected-source record](vba-verification-2026-12-27.md), with its explicit
source revisions, rather than historical counts as current validation.
Linux synthetic tests and cross-compilation do not establish native Windows/Excel/
COM/ADO/printer, real-workbook or full GUI/accessibility acceptance. See
[the review gates](vba-review-followup.md).
