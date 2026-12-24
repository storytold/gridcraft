# VBA v17 — files, Variant records and scoped array locks

Updated: 2026-11-20. This increment extends v16 in all three requested areas.
Install the matching GridCraft and craft-vba together: UserForms capability **12**,
runtime checkpoint **8**, debugger **1**. Restart the runtime when upgrading.
Earlier checkpoint formats are explicitly rejected.

## File statements and disk layout

`Open ... For Binary|Random [Access Read|Write|Read Write] As #n [Len = expression]`,
`Close [#n, ...]`, `Seek #n, position`, `Get #n, [position], variable` and
`Put #n, [position], variable` are implemented. `FreeFile([0|1])`, `LOF(n)`,
`Seek(n)` and `EOF(n)` query the host's logical channels. Positions are one-based;
Random mode positions are records, Binary mode positions are bytes.

The interpreter owns no filesystem handles. GridCraft holds one explicitly authorized
regular file per workbook; a VBA `Open` must name that file. Macro paths never open
another OS handle. Permission defaults to read-only and can be revoked. Changing the
workbook closes its capability; Reset closes logical channels. Channels otherwise
survive interpreter requests in the running application. They are not serialized into
runtime checkpoints or the workbook. External file writes are outside worksheet Undo
and are not rolled back when a macro fails or is cancelled.

Authorize using Editor VBA > Permissions > Binary data file, or the native command:

```json
{"command":"vba.files","params":{"path":"/absolute/path/records.bin","writable":true,"create":true}}
```

`vba.filesStatus {}` queries the grant. `vba.files {path:null}` revokes it. Stored
macros/scripts cannot grant file access; the command is nonrecordable. The implementation
uses a held handle and an exact canonical path, not a directory allowlist. This is a
host capability, not an operating-system sandbox against unrelated local processes.

| Data | Implemented disk representation |
|---|---|
| Byte, Integer, Long | 1, 2 and 4 bytes; checked ranges, little endian |
| Single, Double, Date | IEEE 4 or 8 bytes; non-finite payloads refused |
| Boolean | Signed 16-bit 0 or -1 |
| Fixed string | Exact declared length, Windows-1252, no terminator |
| Variable string | Binary top-level: preallocated character count on Get, no prefix; Random/UDT field: 16-bit byte length |
| Scalar Variant | Supported scalar type descriptor plus payload; Variant strings carry their length |
| UDT | Declaration order, recursively packed, no ABI padding |
| Arrays | First VBA subscript varies fastest on disk; no top-level Binary descriptor; dynamic Random/UDT arrays carry dimension/length/lower-bound descriptors |

A record is limited to 1 MiB, a file to 8 MiB, decoded arrays to 100,000 elements and
nesting to 32 levels. File numbers are 1–511. Random records extend to their record
boundary and retain existing padding where present. Full decoding precedes updating
the destination; truncation does not partially overwrite the original UDT.

Objects, UDTs containing object fields, scalar Variants containing arrays or records,
unsupported descriptors, unrepresentable Windows-1252 text, Currency, Decimal, LongLong
and LongPtr disk values are refused explicitly. The last four require exact/wider
runtime numeric types before disk compatibility can be claimed. Sequential text modes,
OS sharing/Lock/Unlock statements, alternate code pages, files over the limits and full
VBA file-system/runtime error conformance remain outside this increment.

Example: `examples/vba/BinaryDemo.bas`. Replace `GRIDCRAFT_BINARY_DEMO_PATH` with the
same absolute path authorized in the permissions page. `GravarELer` writes and reads
an 8-byte record with Quantity=42 and Code="café"; `LerNovamente` reads it in another
interpreter request. The demo file is synthetic and GridCraft-generated.

## Variant and UDT value interoperability

Record boxing requires a **Public Type in an exposed object module**: the source has
`Attribute VB_Exposed = True`, and the host registers the module as a class. Standard
module/private UDTs cannot be boxed just because the interpreter has a record value.
Boxing/unboxing retains canonical type identity and deep-copies nested record/array
values; object references retain identity. ByVal Variant copies are independent.

Typed arrays keep element metadata inside a Variant, including empty allocations;
`VarType` combines `vbArray` with the element code and `TypeName` reports the element
type. Exposed UDT values report 36 through Variant; exposed UDT arrays report 8228.
Checkpoints validate the metadata and record provenance against current parsed source.
Temporary locks and element aliases are never restored from checkpoint input.

Examples: import `interop/PublicRecords.cls` as a class and `interop/VariantDemo.bas`
as a standard module, then run `CopiarType` and `LerCopia`. Expected: A1=7, B1=36,
C1="Item", A2=7 and B2="ABC ". This is an internal project-level public-record model;
external COM type libraries/IRecordInfo/VT_RECORD marshaling and all Variant coercion
and numeric subtype behavior are not claimed.

## Temporary array locks

Scoped reference-counted leases keep dynamic array storage alive while an element or
record field is passed ByRef, including forwarding through nested calls. Element writes
are visible through the original array during the callee. ReDim, dynamic Erase and
whole-array replacement raise error 10 while storage is leased. A For Each lease refuses
replacement of the enumerated Variant/array. Leases drop on return, Exit For, propagated
errors and other stack exits; structured error recovery keeps still-live continuations
locked. Fixed UDT Erase still retains field slots as in v16.

The supported lvalue forms are declared variables, record fields and array elements.
Full property/indexed-default-member ByRef conversion, every VBA temporary-lock edge
case, general jumps into nested blocks and full language compatibility remain open.

## Public references

- [Put statement](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/put-statement)
- [Get statement](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/get-statement)
- [MS-VBAL file statements](https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/2fd9c1be-0d9a-4b29-b5ac-c9d51ce483cf)
- [Error 10](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/this-array-is-fixed-or-temporarily-locked-error-10)
- [VarType](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/vartype-function)
