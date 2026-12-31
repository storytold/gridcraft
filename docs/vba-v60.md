# VBA v60 — Excel object calculation and formula reads

This increment builds on v59 in the paired community forks. The runtime checkpoint
remains 22 and the host protocol is unchanged. Use the matching craft-vba executable
when running GridCraft's regression macros. Tests and fixtures are original work,
MIT OR Apache-2.0, derived from the public behavior references below.

## Fixed behavior

| Area | Behavior |
| --- | --- |
| Sum, Average, Min, Max | Errors in referenced cells and array elements raise runtime error 1004 instead of being silently discarded. Direct Boolean arguments use one/zero. Direct numeric text uses the existing numeric parser. Text, Booleans and blank entries inside arrays and references are ignored. |
| Count | Direct Booleans and numeric text count as numeric arguments. Errors and nonnumeric text are ignored. In arrays and references only numeric entries count. CountA retains its separate v59 behavior. |
| Aggregate validation | The five numeric aggregates require 1–30 positional arguments, reject named arguments, and share a total one-million-entry budget across referenced cells and arrays. Unsupported objects and nested array elements raise errors. |
| Index and lookups | The formula bridge preserves both dimensions of a VBA array, including Range.Value results. Non-one lower bounds do not change worksheet row/column numbering. One-dimensional arrays are represented as a horizontal row. Escaped quotes, delimiters, Boolean values and error tokens retain their types. |
| Range.Formula | Numeric, text, Boolean and supported CVErr constants retain their value types. Formulas return their text with the leading equals sign. Blank cells return an empty String. Multi-cell reads produce a one-based two-dimensional Variant array. |

For example, Sum(True, "2", 4) returns 7 while Sum(Array(True, "2", 4)) returns 4.
A 2x3 table obtained from Range.Value can be passed directly to Index, VLookup and
HLookup without being flattened into a single column.

Formula reads load raw formula markers and cell values in the same host request.
The host's raw formulas grid is unchanged, preserving the existing value-cache
invalidation and recalculation behavior. The regression macro verifies a dependent
formula after changing its precedent.

## Limits and pending compatibility

Numeric aggregates retain Double arithmetic. Nonfinite values or intermediate sum
overflow raise 1004. Average with no numeric entries raises 1004; Sum, Min, Max and
Count return zero in that case. Empty/Missing entries are skipped; Null raises 94.
Newer host error tokens also propagate in numeric aggregates, even without a legacy
CVErr mapping. Converting those newer tokens to a VBA Error value through Value or
Formula remains a separate compatibility gap. Numeric text retains the interpreter's current locale/parser subset and is not a
claim of full Excel text-to-number compatibility.

The existing delegated functions still use GridCraft's formula evaluator. This fixes
scalar lookups on one- and two-dimensional arrays, not every Index reference/area or
whole-row/column result form. Arrays sent through the formula bridge must be nonempty,
have one or two dimensions and contain at most 10,000 elements. Formula text remains
limited to 65,536 bytes. Unsupported dimensions and empty arrays raise 1004 instead
of silently flattening. Null entries and nested objects/arrays are rejected.

FormulaLocal retains the existing alias behavior and receives the same typed-read fix.
Localized function-name/separator translation, Formula2, R1C1 notation and implicit
intersection parity remain pending. This increment adds no functions to the public
WorksheetFunction list, changes no dependency or workflow and makes no Windows/Excel
runtime certification claim.

## Reproduction and tests

GridCraft includes validation/v60/Excel60.bas with three independent entry points:
Aggregates, Matrices and Formulas. Run them in an expendable workbook. They write
A1:C4, D1:D13 and F1:F13. The integration regressions are in
crates/engine/src/cmd/vba/tests/reliability_v60.rs. Interpreter bridge regressions are
in src/excel/reliability_v60_tests.rs in craft-vba.

Run the normal craft-vba test suite and the VBA host tests with GRIDCRAFT_TEST_VBA
pointing to the freshly built executable, as in docs/vba-integration-v58.md.
The live cases now run through the ordinary resource-aware outer group, without
--include-ignored. For a Portuguese-locale run with required resources:

```sh
GRIDCRAFT_VBA_LOCALE=pt-BR GRIDCRAFT_VBA_REQUIRED=1 GRIDCRAFT_VBA_TEST_FILTER=live_v60 cargo test --locked -p gridcraft-engine --lib live_vba_runtime_regressions
```

The registered names begin with live_v60; reliability_v60 is the source module
name, not a Cargo outer-group selector. See vba-test-resources.md for fixtures.
This is a reproduction command, not a newly executed test.

## Public behavior references

- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.sum
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.average
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.min
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.count
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.index
- https://learn.microsoft.com/office/vba/api/excel.range.formula
