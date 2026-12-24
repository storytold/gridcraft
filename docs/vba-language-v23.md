# VBA language v23: stored Mid assignment and bounded text intrinsics

Updated: 2026-11-21 (America/Sao_Paulo). This increment builds on v22. It does not
complete the VBA language or Excel object model. No dependency is added.

| Construct | Implemented contract |
|---|---|
| `Mid(s, start[, length]) = value`, `Mid$` | Modifies stored String/Variant variables; 1-based start, capped replacement without extending the string; locals, module/Static fields, ByRef parameters, UDT fields and addressed array elements |
| `InStrRev` | Optional start and comparison, overlapping matches, match-end cutoff, empty search string, Null propagation and UTF-16 result positions |
| `Replace` | Optional start/count/comparison, deletion, count zero, empty search string, bounded output; invalid counts/starts report errors |
| `Split` | Optional delimiter/limit/comparison, zero-based arrays independent of Option Base, limit zero and empty input produce empty arrays, adjacent/trailing delimiters retain empty elements |
| Intrinsic argument binding | The three functions above bind their documented names case-insensitively; unknown names, duplicates, missing required arguments and extra arguments fail explicitly |
| Comparison | Replace/Split inherit Option Compare when omitted; InStrRev defaults to binary; `vbTextCompare = 1`, `vbBinaryCompare = 0`, `vbUseCompareOption = -1` selects the module setting |

## Storage, failure and debugger behavior

The parser's existing assignment form is used; no source rewriting or second interpreter
is introduced. Mid resolves the destination storage once. Scoped array leases prevent
ReDim/Erase from invalidating an addressed element during argument/RHS evaluation. The
lease is released on success, errors and stack exit. Existing typed storage, fixed-length
string padding, ByRef aliases, checkpoints and record allocation accounting remain in use.
The complete output is built and checked before the destination is written. Argument/RHS
expressions retain their ordinary side effects; this is not a transactional expression.

Invalid Mid positions/negative length report error 5. Invalid destination forms/types are
compile errors detected on execution, consistent with the current interpreter model.
On Error/Resume and the live debugger apply to the original source statement. Mid is also
available in the paused-frame Immediate window. Runtime checkpoint 9, UserForms 14 and
debugger 4 are unchanged; the interpreter remains protocol-compatible with the v22 host.

## Boundaries

- Rust stores valid Unicode scalar strings. Mid and the three intrinsics count positions
  in UTF-16 units; a Mid/Replace boundary cutting a surrogate pair fails with error 5.
  No lone surrogate is manufactured. Other pre-existing string APIs are not upgraded here.
- Text matching compares Unicode lowercase per scalar, preserving original byte/UTF-16
  offsets. It is not Windows locale collation (ligatures, accent equivalence and full
  locale-specific comparison remain unsupported). Access database comparison is refused.
- Stored Mid targets exclude property expressions/host accessors and implicit With-member
  expressions. Class fields are supported through their ordinary unqualified local scope;
  arbitrary object member destinations are not added by this increment.
- MidB/byte-string mutation, arbitrary BSTR data, general native ABI, external interfaces,
  host WithEvents, predeclared class instances and complete numeric subtype precision remain open.
- Each operation bounds input/output text to 8 MiB, comparison work to 8 Mi scalar
  comparisons and Split results to 100,000 elements. Exceeding a bound reports error 7.
  These limits prevent a short macro statement from bypassing VM allocation/step limits.
- No real Excel installation or Windows execution was used as a conformance oracle.

## Public specifications

Clean-room implementation using public Microsoft documentation:

- https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/2a8f3567-c8e0-4176-a802-cf2edeba425f
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/instrrev-function
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/replace-function
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/split-function

The package's VALIDATION.md records checks actually run, separately from v22's historical
results. The five new interpreter language regressions were also run against the unmodified
v22 interpreter and all five failed, establishing that the tests cover missing behavior.

Workbook Undo restores workbook cells as one macro action. Like the pre-existing session
contract, Undo does not rewind a successful VBA runtime checkpoint. Macro failure/cancellation
is different: the previous checkpoint is retained and workbook writes are rolled back.

Default comparison uses the MS-VBAL runtime description for Replace/Split and the explicit VBA reference default for InStrRev. The specification also contains conflicting declaration/default wording; these choices have synthetic regression coverage and still require Excel acceptance.
