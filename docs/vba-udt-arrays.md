# VBA v15 — first UDT follow-up: ByRef arrays

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-20. This closes the missing record-array parameter binding from v14.
It does not complete all user-defined type or VBA semantics.

Required `ByRef items() As Item` parameters now reference the caller's actual typed array
slot. The callee can allocate an unallocated dynamic array, mutate records, forward it to
another routine and use the existing bounded ReDim Preserve implementation. Fixed and
multidimensional arrays and arrays stored inside another record are addressable too.

Type identity is checked using the canonical module/type name, even for empty arrays.
A different record type is error 13; an omitted required argument is error 449. ByVal,
Optional and ParamArray UDT parameters retain their explicit refusal. No AST, checkpoint
or host protocol layout changes: capability 10 / checkpoint 6 remain compatible with v14.

The first two regression tests failed with error 13 before the fix. Unit tests now cover
allocation, forwarding, resizing, field arrays, multidimensional bounds, fixed strings,
independent request checkpoints, incompatible types and missing arguments. An actual child
addin integration test verifies cell writes and state restoration across requests. The
GridCraft CLI sample writes A1=18, B1="OK  ", C1=3 and A2=19 through the real engine.

Example: examples/vba/UdtArrays.bas. Run UdtArrays.DemonstrarArrays first, then
UdtArrays.AvancarArray. The portable package contains an original GridCraft-generated demo
workbook; no Excel-authored files or Office assets are included.

V16 adds [Erase fixed/dynamic reset and deallocation](vba-erase.md), with temporary array locks still open. Still open in the UDT track: binary
Get/Put and layout interoperability, complete Variant interoperability and broader array/
compiler conformance. Extra-parenthesis argument conversion remains a general VBA gap.

Public references: https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/array-argument-must-be-byref
and https://learn.microsoft.com/en-us/office/vba/language/how-to/user-defined-type-may-not-be-passed-byval.

Version note: the v15 protocol described above is historical; current v16 uses capability 11 / checkpoint 7.
