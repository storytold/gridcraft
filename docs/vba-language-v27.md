# VBA v27 — real binary32 Single

Updated 2026-11-27 (America/Sao_Paulo). This language increment builds on v26;
it does not update the Excel object model or rebase onto upstream main.
Install matching GridCraft and craft-vba builds and restart both processes.
Runtime checkpoint **12** replaces 11. Debugger 4, UserForms 14 and symbols 1
keep their existing protocols. No new dependency was added.

## Supported contract

- `As Single`, `CSng` and decimal numeric literals ending in `!` produce their
  own finite IEEE binary32 values (four bytes), not Double aliases. Assignment
  rounds to 24 significant binary bits. Underflow rounds to zero or a subnormal.
  `TypeName` returns Single, `VarType` 4, Len/LenB 4; typed arrays return 8196.
- Single plus/minus/times/divided by Single or small integral/Boolean/Empty
  operands uses binary32 arithmetic. Long/LongLong/Double promotion, Currency
  multiplication and Decimal mixed arithmetic follow the effective-type subset
  documented by MS-VBAL. Integer division/remainder first check integral operand
  bounds. Overflow raises 6; zero divisor 11 (0/0 follows the existing error-6
  rule). The general Variant overflow-promotion matrix is still incomplete.
- Double and invariant decimal text conversions check source range before
  rounding. Decimal/Currency and LongLong conversions avoid a binary64
  intermediate: values just above a binary32 midpoint round correctly instead
  of being rounded to a binary64 tie first. Conversion inputs are limited to
  4096 bytes and exponents -10000..10000. Null raises 94, invalid syntax/type 13.
- CStr and automatic debugger previews use seven significant decimal digits for
  Single. This familiar display is not a lossless serialization of all 32 bits.
  CDbl explicitly widens the existing binary32 value; it does not recover digits
  already rounded away. Abs, Int, Fix, Round and unary minus retain Single.
- Scalars, function returns, UDT fields, ByRef arguments, typed arrays, Variant
  arrays, array copies, ReDim Preserve and Erase retain Single identity. A typed
  Single ByRef parameter refuses an incompatible slot before the callee runs.
  Typed Single For counters convert the limit and step to the counter type.
- Binary/Random Get/Put use four little-endian IEEE bytes and Variant tag 4.
  NaN/infinite payloads and truncated data are rejected. Existing I/O bounds
  and all-or-nothing decoded record/array updates remain in force.
- Checkpoint 12 stores `["single","<eight lower-case hex IEEE bits>"]`.
  It preserves subnormals and negative zero without JSON float conversion.
  Decoder checks bit encoding, finiteness and declared scalar/array types before
  replacing live state. The bridge refuses an old checkpoint build.
- Pure debugger inspection supports Single literals/CSng without invoking host
  objects, native calls or VBA properties. Existing live-stack behavior remains.

## Explicit boundaries

This does not complete VBA conformance. Identifier declaration suffixes (`Dim x!`),
typed Const fidelity, regional conversions and the full coercion/overflow matrix
remain separate work. Text inputs use invariant `.` syntax. Unsupported special
floating values are errors; IEEE NaN/Infinity arithmetic is not exposed as VBA values.

Worksheet numeric cells are binary64. Widening a finite Single into a numeric cell
is exact, so it retains its binary32 rounding. Reading a cell into an untyped
Variant still yields the workbook's numeric type; assign/CSng explicitly when a
Single is required. The original example makes the difference visible using
16777216 + 1 and repeated 0.1 additions. Workbook Undo restores cell edits, not a
successful VM checkpoint; a failed macro rolls back cells and pending runtime.

COM VT_R4 and ADO Single parameter marshaling are outside this increment and are
explicitly refused. Use an explicit CDbl/CStr conversion when desired. General
numeric formatting and other transcendental functions retain their existing paths.
Decimal binary Get/Put, regional conversion, broader native signatures and full
Excel/UserForms/COM behavior remain open. Checkpoints remain session data, not XLSM.

All samples/regressions are original. No Office source, assets or Office-authored
files are redistributed. Tests cover the stated subset; independent Excel and real
Windows execution remain pending.

## Public references

- [Single data type](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/single-data-type)
- [Type conversion functions](https://learn.microsoft.com/en-us/office/vba/language/concepts/getting-started/type-conversion-functions)
- [MS-VBAL](https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/d5418146-0bd2-45eb-9c7a-fd9502722c74), revision 3.0, sections 2.1, 5.5 and 5.6.9.
