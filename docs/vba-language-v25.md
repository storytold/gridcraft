# VBA v25 — exact Currency values

Updated 2026-11-26 (America/Sao_Paulo). Matching GridCraft and craft-vba builds
are required. Runtime checkpoint **10** replaces 9; UserForms 14, debugger 4 and
symbols metadata 1 retain their existing protocols. No dependency was added.

Currency now has its own signed i64 representation scaled by 10,000, covering
−922337203685477.5808 through 922337203685477.5807. It is no longer an alias for
Double. Decimal text and Currency arithmetic never pass through floating point.

## Supported contract

- `As Currency`, `CCur`, decimal literals with `@`, minimum negative literal,
  zero initialization, ByVal/ByRef, function return values, UDT fields, typed
  arrays, Variant values and Static/module variables retain Currency identity.
- Conversions round ties to even, check overflow (error 6), reject invalid
  syntax/types (13) and Null (94). CInt/CLng use exact integer rounding.
  Double conversion rounds the exact finite binary input once.
- Currency addition/subtraction and Currency/integral multiplication use checked
  i128 intermediates. Multiplication by Double or String and division produce
  Double; Date retains existing Date rules. Currency comparisons and Currency
  loop-counter termination preserve the last four digits even at large values.
- CStr preserves all Currency digits; TypeName is `Currency`, VarType is 6
  (8198 for typed arrays). Len/LenB return 8. Abs, Int, Fix and Round retain
  Currency; negating/abs of the minimum value reports overflow.
- Binary/Random Get/Put store scaled i64 little endian (Variant tag 6).
  Existing bounded typed-array/record codecs and transactional reads apply.
- Checkpoint 10 uses `["currency", "<scaled signed integer>"]`. Canonical decimal
  integer strings avoid JSON floating-point loss. Malformed or old checkpoints
  are rejected atomically, and the bridge checks capability before execution.
- Pure debugger expressions and stored-value previews retain exact digits.
  Successful macros update the real workbook and recalculate dependencies;
  a failed macro rolls back cell writes and the pending runtime state.

## Explicit limits

This is an incremental language implementation, not complete VBA compatibility.
Currency **identifier** declaration suffixes (`Dim price@`) remain unsupported;
use `Dim price As Currency`. Typed Const declarations retain the interpreter's
existing limitations. Variant overflow promotion is not modeled: Currency
overflow raises error 6, including when a Variant holds the operand.

String conversion currently accepts bounded (4096 bytes), invariant decimal
syntax with `.` and an optional exponent −10000..10000. Locale-specific grouping,
decimal commas and currency symbols are rejected. CStr also uses invariant `.`.
General Format operations retain the existing floating-point implementation.
There is no claim of regional-format parity or independent Excel execution.

Workbook numeric cells and host numeric JSON are binary64. Passing a Currency
number to `Range.Value` converts at that boundary; very large values can lose
low digits. Assign `CStr(amount)` to retain exact text. COM VT_CY and native ADO
Currency marshaling are not implemented; those arguments are explicitly refused,
so callers must choose an explicit conversion. Currency Dictionary keys and
arbitrary native ABI values are not supported in this increment.

Decimal/CDec, exact LongLong/LongPtr, Single rounding and wider native/COM types
remain separate work. Existing CDec approximation is not a Decimal implementation.
Workbook Undo restores cell edits, not successful VBA runtime checkpoints.

## Public clean-room references

- [Currency data type](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/currency-data-type)
- [Type conversion functions](https://learn.microsoft.com/en-us/office/vba/language/concepts/getting-started/type-conversion-functions)
- [MS-VBAL](https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/d5418146-0bd2-45eb-9c7a-fd9502722c74),
  revision 3.0 (2026-08-18), sections 5.5 and 5.6.9 (coercion/operator tables).

All regression programs and samples are original. No Office code, assets,
libraries or Office-generated files are included.
