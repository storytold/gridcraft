# VBA v62 — small range additions and depreciation functions

> Historical validation note: this document records the increment before publication.
> See the [current integration inventory](vba-community-status.md) for publication,
> support boundaries and the remaining roadmap.

Local increment on top of v61. Nothing in this increment has been sent to GitHub.
Build the matching craft-vba and GridCraft components. Checkpoint 22, dependencies
and workflows are unchanged. Tests, fixtures and implementations are original,
MIT OR Apache-2.0, based on the public contracts listed below.

## Implemented

| API | Behavior |
| --- | --- |
| Range.HasFormula | Read-only Variant. True when every cell has a stored formula, False when none does, Null for mixed ranges. Reads actual formula metadata, including formulas whose result is empty or an error. |
| Sparse formula checks | HasFormula supports entire rows, columns and sheets without constructing a dense value/formula grid. Multiple areas combine their Boolean/Null results instead of returning the first area alone. |
| Range.Locked | Reads and writes the native style protection flag. True/False for uniform ranges, Null for mixed ranges. |
| Range.FormulaHidden | Reads and writes the native formula-visibility protection flag. Mixed ranges return Null. Visibility depends on worksheet protection, as in the existing formula-bar implementation. |
| Protection writes | Reuse home.formatCells and its protection checks. A protected sheet cannot be unlocked or have its protection flags changed merely because formatting is allowed. Setter errors are reported at synchronization during the assignment. Existing workbook undo covers the changes. |
| WorksheetFunction.SumIfs / CountIfs | Delegate to the native criteria evaluator, with range arguments, paired criteria, error propagation and argument validation. |
| WorksheetFunction.SumProduct | Delegates to the native evaluator and preserves one- and two-dimensional array shape. |
| WorksheetFunction.Text | Uses the native spreadsheet number-format implementation and returns text. |
| SLN / SYD | Pure VBA language intrinsics returning Double. Positional and case-insensitive named arguments are supported, including SYD's Period parameter. They require no workbook or calculation-host call. |
| Editor | Completion includes the new range properties, four worksheet functions and SLN/SYD. Signature help covers the new functions. |

## Limits

Formatting reads/writes retain the existing one-million-cell limit per rectangle;
mixed multi-area protection reads also have a one-million-cell combined budget.
HasFormula is sparse and does not use that dense-read limit. Its definition follows
stored formula cells; this does not add legacy array-formula or spill-child expansion.
HasFormula remains read-only.

WorksheetFunction calls remain positional, with at most 30 arguments and the existing
65,536-byte generated-formula budget. Array arguments retain the 10,000-element limit.
SumIfs and CountIfs require worksheet Range arguments for their sum/criteria ranges.
These additions use existing criteria, wildcard, formatting and locale behavior of the
native engine; they do not implement new calculation algorithms or the full remaining
WorksheetFunction catalog. Cross-workbook argument limitations are unchanged.

SLN uses (Cost - Salvage) / Life and rejects zero Life with error 5. SYD uses the
sum-of-years-digits formula and requires positive Life and 0 < Period <= Life.
Double coercions follow the interpreter's current numeric/locale behavior. Missing
required arguments raise 449, extra arguments 450, Null 94 and invalid numeric types
13. Nonfinite inputs/intermediates/results raise overflow 6. This is not a claim of
Windows/Excel acceptance over every undocumented financial edge case.

Value writes retain the existing queued behavior. A rejected content write may surface
at the next synchronization/read; the protection regression deliberately forces this
boundary before inspecting Err. The new protection-property setters synchronize their
own assignments immediately. This increment does not redesign value-write batching.

## Original regression examples

GridCraft includes validation/v62/Easy62.bas with FormulaFlags, WorksheetFunctions,
Protection and Depreciation entry points. Use an expendable workbook. Protection
leaves the sheet protected. The examples cover mixed formula/style ranges, empty-result
formulas, sparse whole-column reads, multiple areas, criteria/wildcards, matrix products,
text formatting, numeric errors, named depreciation arguments and guarded flag changes.

Interpreter tests are in src/vba/easy_v62_tests.rs. Live host tests and the sparse
metadata regression are in crates/engine/src/cmd/vba/tests/easy_v62.rs. Live tests use
the repository's --include-ignored convention and the matching GRIDCRAFT_TEST_VBA.

The next planned focus is the VBA language: date/time literals, remaining financial
intrinsics, byte-oriented operations and richer formatting/regional behavior. FormulaR1C1
and advanced charts remain on the roadmap; they are not part of this small increment.

## Public behavior references

- https://learn.microsoft.com/office/vba/api/excel.range.hasformula
- https://learn.microsoft.com/office/vba/api/excel.range.locked
- https://learn.microsoft.com/office/vba/api/excel.range.formulahidden
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.sumifs
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.countifs
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.sumproduct
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.text
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/sln-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/syd-function

## Verified checks for the local v62 increment

| Check | Result |
| --- | --- |
| Interpreter unit / process | 337 / 14 passed |
| Full VBA host selection, including opt-in live tests | 162 passed |
| Default engine selection | 1594 passed; 137 opt-in tests ignored by that selection |
| Editor intelligence | 25 passed |
| New interpreter / host selections in pt-BR | 3 / 5 passed |
| MCP using rebuilt executables | formula flags, criteria/matrices, depreciation and protection passed |
| Formatting / clippy / layers / asset attribution | passed |

The selections overlap. Ten original test functions were added. Four new live tests
follow the existing --include-ignored convention and were explicitly executed.
Clippy used the same historical command-line exceptions as v61; no new allow was
added to code or configuration. Windows/Excel, full GUI interaction and WASM
acceptance were not performed. No changes have been published to GitHub.
