# VBA v26 — Decimal and 64-bit integers

Updated 2026-11-27 (America/Sao_Paulo). Incremental compatibility, not complete
VBA. Install matching GridCraft and craft-vba builds and restart both processes.
Checkpoint **11** replaces 10; debugger 4, UserForms 14 and symbols 1 remain.

## Numeric contract

- `CDec` creates a Decimal **Variant subtype** with a signed 96-bit coefficient
  and decimal scale 0–28. `Dim d As Decimal` (also arrays/parameters/returns) is
  rejected; use `As Variant`. CStr/TypeName/VarType retain Decimal identity (14).
- Decimal addition, subtraction, multiplication, decimal division, comparisons,
  negation, Abs, Int, Fix and banker-rounded Round use checked decimal arithmetic.
  Mixed operators follow the documented effective-type subset: Decimal wins for
  +/−/*; division involving Double/String/Currency/Date returns Double.
  Integer division and logical operators retain integral coercion rules.
- LongLong is a checked signed 64-bit value, available on 64-bit builds.
  `LongPtr`/`CLngPtr` alias LongLong on 64-bit and Long on 32-bit. `CLngLng`
  is available on 64-bit only. Decimal/CCur and signed-integer conversions avoid
  a binary64 intermediate. Finite Double inputs already carry binary rounding.
- Explicit integral `^` literals, hex/octal 64-bit literals, the minimum signed
  literal, checked +/−/*, comparisons, integer division/remainder and 64-bit
  logical operations preserve all bits. Unsuffixed `2^3` remains exponentiation.
  Use `As LongLong`/`As LongPtr` for declarations; identifier suffixes remain open.
- Required ByRef wide integer parameters reject narrower slots before execution.
  Underlying LongPtr aliases, UDT fields, typed arrays, Variant arrays, deep array
  copies, ReDim Preserve and module/Static variables retain numeric identity.
  TypeName/VarType report LongLong/20 (LongLong arrays: 8212) on 64-bit.
- Binary/Random Get/Put support 8-byte little-endian LongLong, Variant tag 20.
  Decimal binary Get/Put is explicitly refused, pending a verified MS-OAUT codec.
- Checkpoint 11 represents LongLong as `["longlong","<signed i64>"]` and
  Decimal as `["decimal","<signed coefficient>",scale]`. Canonical strings,
  ranges, declared slot/array types and scales are validated before atomic import.
  Stale checkpoint builds are rejected during the bridge handshake.
- Debugger pure expressions and stored-value inspection preserve exact digits;
  the added conversion intrinsics never invoke VBA getters, native or host calls.

## Boundaries and remaining work

Invariant strings only: decimal point `.`, optional exponent −10000..10000,
4096-byte conversion input. Invalid syntax/type is error 13, Null 94, overflow 6,
zero divisor 11 (0/0 follows the existing overflow rule). Decimal rounds ties to
an even coefficient at representable precision; underflow rounds to zero.
`CDec(Double)` converts the existing binary value, not its original source text.
Use strings for exact decimal constants. General Format and transcendental
functions still use the existing floating-point paths. Single precision and the
complete Variant overflow-promotion matrix remain open. Len/LenB on Decimal
follow the current Variant/string path; exact VBA length semantics remain open.

Workbook numeric cells are binary64: conversion at Range.Value may lose low
bits/digits of large LongLong/Decimal/Currency values. Use CStr to store exact
text. COM/ADO numeric marshaling for these three types and Dictionary numeric
keys are explicitly refused; explicit string/Double conversion is required.
These new types do **not** enable arbitrary native ABI/pointer access. Only the
existing six verified native signatures are supported.

The engine stores runtime state only after successful macros; overflow rolls
back cells and pending runtime. Workbook Undo restores cells, not a successful
VM checkpoint. Checkpoints are host-held session data, not written into XLSM.
The original `examples/vba/numeric_v26/NumericDemo.bas` exercises these boundaries.
No independent Excel run or real Windows execution has been performed here.

## Dependency and public references

`rust_decimal` 1.39.0, MIT, MSRV 1.67.1, is pinned with default features disabled
and only std enabled. Enabled arithmetic dependencies are arrayvec/num-traits
(MIT or Apache-2.0); corresponding notices are retained in craft-vba/licenses.
No proprietary VBA runtime or Office assets are redistributed.

- [Decimal](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/decimal-data-type)
- [LongPtr](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/longptr-data-type)
- [Conversions](https://learn.microsoft.com/en-us/office/vba/language/concepts/getting-started/type-conversion-functions)
- [MS-VBAL](https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/d5418146-0bd2-45eb-9c7a-fd9502722c74), revision 3.0, sections 2.1, 5.5 and 5.6.9.
