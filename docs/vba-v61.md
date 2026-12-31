# VBA v61 — explicit calculation and real calculation modes

> Historical validation note: this document records the increment before publication.
> See the [current integration inventory](vba-community-status.md) for publication,
> support boundaries and the remaining roadmap.

Local development increment on top of the paired v60 forks. These changes have not
been sent to GitHub. Build and use the matching GridCraft and craft-vba executables.
The runtime checkpoint remains 22. The host adds calculation operations without
changing existing requests or adding dependencies.

## Implemented behavior

| API | Behavior |
| --- | --- |
| Application.Calculation | Reads actual workbook calculation settings. Setting automatic (-4105), manual (-4135) or semiautomatic (2) updates the open workbooks through the engine's calculation-options command. Unsupported mode numbers raise 1004. |
| Application.Calculate / Calculate | Flushes queued writes and recalculates the open workbooks, including while the mode is manual. Does not switch calculation mode. |
| Worksheet.Calculate | Calculates formula anchors on the specified worksheet, using the existing cached values of precedents on other sheets. |
| Range.Calculate / Rows.Calculate / Columns.Calculate | Calculates formula anchors inside the selected rectangle, preserving dependency order within the selection. Supports sparse whole-row/column selections without reading a dense grid. |
| Caches | Explicit calculation and mode changes invalidate formula-value caches in the interpreter's workbook contexts. Reads after recalculation see the new values. |
| Workbook creation | Workbooks.Add and Workbooks.Open inherit the macro project's current calculation mode. |
| Transactions | Successful mode changes persist between macro calls. Workbook undo restores the actual mode. Unhandled errors and cancellation roll back settings and cached results in the participating workbooks through the existing transaction groups. |
| Editor / engine | Completion exposes Calculate and Calculation in their supported contexts. formulas.calculateSheet now respects its sheet argument, and formulas.calculateRange exposes selection calculation to the command interface. |

EnableEvents already had a real implementation before this increment and was preserved.

## Scope and limits

GridCraft stores calculation mode in each workbook. Before an explicit Application
assignment, the getter uses the macro project's workbook setting. An assignment applies
to all currently open workbooks in the session (at most 64). This is not a new global
mode preference for every workbook opened independently through the desktop UI.
VBA-created/opened workbooks inherit the project mode; broader application startup,
external-workbook and desktop document-opening policy remains separate work.

The semiautomatic value maps to GridCraft's existing AutomaticExceptTables model.
Its round-trip is tested; this increment does not implement additional what-if data-table
semantics beyond the engine's existing behavior.

Selective calculation reuses the formula evaluator, spill handling and iteration
settings. Precedents outside the selection retain their cached values, and dependents
outside it are not calculated. Selecting a spilling formula's anchor can update the
whole spill outside the requested rectangle. Selecting only a spill child does not
expand the selection to its anchor in this increment. Multi-area Calculate, CalculateFull,
CalculateFullRebuild, CalculationState, CalculateBeforeSave, UDF registration and
worksheet/application Calculate events remain pending.

ScreenUpdating, DisplayAlerts, Interactive and StatusBar retain their previous limitations.
FormulaR1C1 and localized formula translation are not implemented by this increment.

## Tests and provenance

All new tests and validation/v61/Calculation61.bas are original, MIT OR Apache-2.0.
Interpreter tests check mode changes, rejection of bad arguments, write flushing and
fresh reads. Calc tests check selected dependency order, cached external precedents and
spill growth/shrinkage. Live host tests check all three Calculate scopes, multiple books,
mode persistence/undo, invalid selectors, failure and cooperative cancellation.
The new live tests follow the existing --include-ignored convention and require the
matching GRIDCRAFT_TEST_VBA executable.

Use the ordinary interpreter tests and the VBA host selection from
[v58 setup](vba-integration-v58.md). Run gridcraft-calc with the repository's default
optimization profile, including its existing small-stack tests. The UI completion tests
run under the existing intelligence test selection. Windows/Excel interoperability
remains a separate acceptance step.

Public behavior references:

- https://learn.microsoft.com/office/vba/api/excel.application.calculation
- https://learn.microsoft.com/office/vba/api/excel.xlcalculation
- https://learn.microsoft.com/office/vba/api/excel.application.calculate
- https://learn.microsoft.com/office/vba/api/excel.range.calculate

## Verified Linux checks for this local increment

| Check | Result |
| --- | --- |
| craft-vba unit / process | 334 / 14 passed |
| VBA host selection, explicitly including ignored live tests | 157 passed |
| Default engine selection | 1593 passed, 133 existing/opt-in tests ignored |
| Calc with repository default optimization | 264 unit + 1 integration passed, 3 existing tests ignored |
| Editor intelligence | 23 passed |
| New interpreter / host selections in pt-BR | 2 / 6 passed |
| Live MCP using rebuilt executables | mode, explicit calculation, scope, cache reads and command registration passed |
| Formatting, clippy, layer checks and asset attribution | passed |

The selections overlap. Eleven original test functions were added. Clippy retained
the historical command-line exceptions for chunks_exact_to_as_chunks and
needless_range_loop (plus manual_range_patterns in craft-vba); no new lint allow was
added. Checkpoint, dependency locks and workflows are unchanged.

A diagnostic full Calc run with an opt-level=0 override overflowed an existing
small-stack test. The unchanged pre-v61 Calc sources reproduced that failure under
the same override. The complete Calc suite above passed with the repository's
default optimization settings, without removing, modifying or skipping that test.
Windows/Excel, GUI interaction and WASM acceptance were not performed.
