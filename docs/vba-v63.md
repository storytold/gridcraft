# VBA v63 — Date literals and UTF-16 / byte string operations

> Historical validation note: this document records the increment before publication.
> See the [current integration inventory](vba-community-status.md) for publication,
> support boundaries and the remaining roadmap.

Local language increment on top of v62. Build the paired craft-vba and GridCraft
components. This increment has not been published to GitHub or reviewed by the
original maintainers. Checkpoint 22, dependencies, lockfiles and workflows are
unchanged. Implementations, tests and fixtures are original, MIT OR Apache-2.0,
based on the public behavior references below.

## Implemented

| API / behavior | Supported behavior |
| --- | --- |
| Date/time source literals | Recognize bounded #...# source literals and retain the Date type through expressions, constants, optional defaults and debugger evaluation. |
| UTF-16 slices | Left, Right and Mid, including their dollar forms, count UTF-16 code units. A slice can retain an individual surrogate without replacing its bytes. |
| Word conversion | AscW returns the first signed 16-bit code unit. ChrW accepts -32768 through 65535 and preserves that word, including a single surrogate. |
| Search / comparison | Binary InStr returns UTF-16 positions. String comparison and StrComp preserve UTF-16 words. Text comparison retains the existing lowercase-based subset, including whole-string context for Greek final sigma. |
| Byte functions | AscB, ChrB, LeftB, RightB, MidB and binary InStrB operate on the internal byte image. Supported string-returning functions include dollar forms. Odd byte lengths remain intact. |
| Concatenation / persistence | String & and string + preserve raw bytes. The existing checkpoint representation retains odd byte strings and isolated surrogate words between macro calls. |
| QBColor | Pure language intrinsic returning a Long for palette indices 0 through 15. Supports the named Color argument. |
| Editor | Completion includes the six byte functions and QBColor. Signature help covers byte slicing/conversion, ChrW and QBColor. |

## Literal grammar and limits

Supported numeric dates use month/day/year or year/month/day, with slash or hyphen
separators. Examples: #12/22/2026#, #2026-12-22#, #12/22/2026 8:30 PM#.
Two-digit month/day/year dates use a fixed 1930–2029 window. English month forms
include #February 12, 1969#, #Feb 12, 1969#, #12 February 1969# and #12/Feb/1969#.

Times accept 24-hour hour:minute[:second[.fraction]], or a 12-hour time followed by
AM/PM, including hour-only AM/PM. A time alone uses the existing 1899-12-30 epoch;
dates and negative fractional serials use the existing OLE Date conversion. Supported
years are 100 through 9999. Impossible dates and leap seconds are rejected.

Parsing uses chrono and is independent of GRIDCRAFT_VBA_LOCALE, including pt-BR.
A literal must close on the same physical line and contain at most 128 bytes. This
is an explicit subset: omitted years, localized month names, project-specific date
syntax, configurable two-digit-year cutoffs and non-Gregorian calendars remain work.
Invalid literals produce a compile error. Existing file numbers such as Print #1
and the numeric Double suffix 1# retain their meanings. Preprocessor directives
such as #If are not implemented by this change.

## String limits and unsupported behavior

Operations in the new string module limit each input/output to 8 MiB, with an
8-million-unit comparison-work budget for search. Excessive work reports error 7.
Lengths and starts use Long coercion. Negative lengths and starts below one report
error 5; overflow reports 6. Variant slice functions propagate Null; their dollar
forms reject Null with error 94. ChrB accepts 0 through 255. Missing required
arguments report 449 and excess arguments report 450.

InStr and InStrB support the documented positional two-, three- and four-argument
forms. Named arguments are explicitly rejected with error 448. InStrB implements
binary comparison only; explicit text comparison, or an inherited Option Compare
Text mode, reports error 5. Specify vbBinaryCompare for byte searches. Named
arguments are supported for slicing, conversion, StrComp and QBColor.

This is not full Windows NLS, ANSI/DBCS or BSTR interoperability. Text comparison
uses Unicode lowercase rather than regional linguistic collation. Other text
operations, Like, Mid assignment, casing and reversal still need broader Unicode
and locale audits. User-facing display and external text export require valid
Unicode and can show replacement characters for lone surrogates; preservation
here applies to internal raw strings and existing runtime checkpoints. COM BSTR
transport remains separate. Source-module codepage handling is unchanged. The
live examples construct surrogate/byte values from ASCII source to avoid OVBA
codepage replacement of supplementary characters.

## Regressions and verification

Original fixture validation/v63/Language63.bas has Dates, UnicodePrepare, ReadBack
and BytesAndColor entry points. Use an expendable workbook; these write D, F and H
columns. Run UnicodePrepare and then ReadBack to exercise state across macro calls.
Runtime regressions are in src/vba/language_v63_tests.rs. GridCraft live regressions
are in crates/engine/src/cmd/vba/tests/language_v63.rs and use the existing opt-in
--include-ignored convention with the matching GRIDCRAFT_TEST_VBA executable.

| Check | Result |
| --- | --- |
| Interpreter unit / process | 343 / 14 passed |
| Full VBA host selection, including opt-in live tests | 165 passed |
| Default engine selection | 1594 passed; 140 opt-in tests ignored by that selection |
| Editor intelligence | 27 passed |
| New interpreter / host selections in pt-BR | 6 / 3 passed |
| MCP with rebuilt executables and pt-BR | Date values/types/defaults, UTF-16/byte state across calls, Greek casing, QBColor and invalid-literal rejection passed |
| Formatting / clippy / layers / asset attribution | passed |

Selections overlap. Eleven original test functions were added: six interpreter,
three live host and two editor tests. All three new opt-in live tests were executed.
This milestone used historical command-line exceptions. The original integration
added six source allowances. See [their removal](vba-review-followup.md). Windows/Excel, full GUI interaction and WASM
acceptance were not performed. The calculation implementation was not changed in v63.

## Public behavior references

- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/left-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/right-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/mid-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/instr-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/asc-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/chr-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/strcomp-function
- https://learn.microsoft.com/office/vba/language/reference/user-interface-help/qbcolor-function
- https://learn.microsoft.com/office/vba/language/glossary/vbe-glossary
