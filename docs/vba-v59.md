# VBA v59 — small language additions and MCP module deletion

> Milestone contract. Later work, including v60 aggregate fixes and the shared-library
> move, supersedes older future-work/layout statements. Use the current integration
> inventory and resource contract for current setup and acceptance.

This increment builds on the paired v58 integration in Matheus-TestUser1/craft-vba
and Matheus-TestUser1/gridcraft. The runtime checkpoint remains 22. Build the two
components from this increment together. All examples and tests are original,
MIT OR Apache-2.0, based on public VBA documentation.

## Implemented

| Area | Behavior |
| --- | --- |
| Weekday | Honors firstdayofweek 1 through 7, accepts the existing date conversions, returns Null for Null and handles negative OLE date fractions consistently with DatePart. |
| MonthName / WeekdayName | Full and abbreviated names reuse the en-US and pt-BR locale tables already used by Format. Named arguments and an explicit first day are supported. |
| Switch | Expression/value pairs select the first true condition. No match returns Null. Arguments are evaluated eagerly by the interpreter. |
| Filter | One-dimensional input, include/exclude, binary/text comparison, inherited Option Compare when omitted and explicit vbUseCompareOption. Returns a zero-based String array, including an initialized empty array when there is no match. Source bounds and contents are preserved. |
| Partition | Validates start, stop and interval, rounds numeric inputs using the existing Long conversion, and pads the reported bounds, including outside values and a final partial interval. Null propagates. |
| Error / Error$ | Returns the existing runtime message for a code. Without a code, reads the current error description. Zero yields an empty string. Querying a message does not clear Err. Error as a statement raises through the existing Err.Raise implementation. |
| WorksheetFunction.CountA | Counts text, empty strings, booleans, errors and numbers in direct arguments, arrays and ranges. Empty values and empty cells are omitted. This path is independent of numeric aggregation. |
| MCP | execute_command can now call vba.deleteModule with a module name. Standard and ordinary class modules can be removed and the operation supports workbook undo/redo. A successful delete resets stopped VBA runtime state. |
| Editor | Completion and signature help cover the new intrinsics. WorksheetFunction completion also includes the six existing aggregate methods. |

## Scope and limits

The date names use the existing two locale profiles. WeekdayName without a first
day uses Sunday, the default of these profiles. An explicit vbUseSystem value of
zero still raises error 5, consistently with the existing week-rule implementation.
Custom Windows NLS week settings, additional locales and non-Gregorian calendars
remain open.

Filter uses the bounded Unicode text comparison already present in string operations.
It accepts at most 100,000 source entries and applies the existing 8 MiB string/work
budgets. Database comparison, multidimensional and uninitialized inputs are rejected.
The empty result has LBound 0 and UBound -1. String-array type reporting now uses
String() and VarType 8200, including across persisted runtime state.

Partition uses signed 32-bit Long arguments and wider internal bound arithmetic.
Error accepts the standard error-code range 0 through 65535 and the current English
message catalog. Unknown valid codes use the existing application-defined fallback.
This does not add a complete localized catalog of every Office error message.

CountA accepts up to 30 arguments and a combined budget of one million referenced
cells/array entries. Null scalar values report invalid use of Null. Named CountA
arguments remain unsupported. Fixes to Sum/Average/Min/Max error propagation, lookup
matrix serialization, formula localization and financial functions remain separate work.

MCP deletion protects document modules and UserForm designers. Stop macro execution
and close visible forms before deleting. The command does not execute VBA, bypass
workbook trust, or delete source files from an external folder. Native and text form
designer deletion remains separate work.

## Example and verification

GridCraft includes validation/v59/Easy59.bas. Run Easy59.Example in a blank workbook.
It writes A1:B6 and D1:D8. It demonstrates date names, filtering, error messages and
CountA over actual cells, including a formula that returns an empty string.

The interpreter regressions are in src/vba/easy_v59_tests.rs. The host regressions
are in crates/engine/src/cmd/vba/tests/easy_v59.rs. Run the normal interpreter tests
and the current resource-aware host group with the matching binary and fixtures:

```sh
GRIDCRAFT_VBA_LOCALE=pt-BR GRIDCRAFT_VBA_REQUIRED=1 GRIDCRAFT_VBA_TEST_FILTER=live_v59 cargo test --locked -p gridcraft-engine --lib live_vba_runtime_regressions
```

The outer group is selected by Cargo; the inner filter matches registered case
names. Filtering Cargo by easy_v59 alone does not select the live group. This is
a reproduction command, not a newly executed test. Editor intelligence tests cover completion
and named/variadic parameter hints without running macros.

## Public behavior references

- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/weekday-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/monthname-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/weekdayname-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/switch-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/filter-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/partition-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/error-function
- https://learn.microsoft.com/office/vba/api/excel.worksheetfunction.counta

The Filter runtime default follows the calling module Option Compare as specified in
https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/22ca3cbf-f56b-4795-8f9c-f0a59414eaad.
