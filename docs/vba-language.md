# VBA language milestone v13

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-18 (America/Sao_Paulo). This milestone adds typed records, enum type
names and structured GoSub/error recovery. It does not complete MS-VBAL conformance.
The v13 host and interpreter were installed together: UserForms capability 9, runtime
checkpoint 5, debugger capability 1. No new dependency or native library loader is added.

## Implemented language behavior

| Construct | Behavior exercised by tests |
|---|---|
| `Private/Public Type ... End Type` | Named fields, primitive values, variable-length strings, object references, nested records and supported array fields |
| `Dim`, module variables, `Static` | Record defaults and stable field storage; record state survives interpreter requests |
| `a = b` for equal record types | Copies field values and array contents; references to objects retain object identity |
| `ByRef p As RecordType` | Mutates actual caller storage, including addressed fields and record-array elements; whole-record assignment preserves field storage |
| `ByVal p As RecordType` | Refused as a compile error, following VBA's ByRef-only rule for user-defined types |
| Record arrays | Independent element defaults; indexing, element assignment, dynamic allocation and supported ReDim Preserve behavior |
| `Enum` used as a declared type | Long storage; qualified `EnumName.Member` values and supported constant array bounds |
| `GoSub label` / `Return` | Nested calls within the current procedure, including a call made inside a loop; numeric labels; returns in last-called order |
| `Resume` / `Resume 0` | Retries the failed AST statement after its handler returns; a failure in a called procedure retries the caller's call statement |
| `Resume Next` | Continues at the failed statement's next sibling, preserving surrounding structured loops/branches |
| `Resume label` | Leaves the handler and branches within the procedure |

The sample `examples/vba/LanguageDemo.bas` copies a Produto record, changes the copy,
repairs a zero divisor with Resume and writes cells through GoSub/Return. Expected
results: A1 = Madeira, B1 = 3, C1 = 9, D1 = 6.25.

## Implementation and limits

Records are a distinct `Value::Record`, not class objects or shared dictionaries. A record
has declared identity (module and type name) and typed field slots. Copies recursively
copy record/array data, while object handles keep their identities. Assignment into a
record updates its existing field slots, preserving ByRef addresses. `Set` is reserved
for object references; record value assignment uses ordinary `=`. Qualified module type
names and public/private visibility are checked for the implemented declaration paths.

Construction/copy has a conservative 100,000-value budget per interpreter, shared by record
fields, record-array elements and copies. Nesting is limited to 32 record/data levels;
records have at most 256 declared fields, with 128-byte type/field names. Record-field
string writes and value copies share a conservative cumulative 8 MiB byte budget. Bounds are checked and charged before allocating
record field arrays. This budget can refuse very large or copy-heavy macros; it is not a
performance/size parity claim. Existing script step, call-depth and checkpoint limits apply.

Runtime checkpoint 5 encodes record nodes with typed field slots. The decoder checks known
type identities, field names, duplicate/missing fields, declared types, array flags and
primitive value representations before replacing runtime state. Records participate in
class-reference scanning. Cyclic container data is refused by the existing bounded encoder;
class arena identities retain their existing behavior. Debug inspection shows a shallow
`<Type Name: N fields>` preview without evaluating fields/properties.

Error handlers execute while the failed block's Rust continuation remains live. Resume does
not replay preceding statements in that block, and Resume Next does not discard the rest of
a loop body. An error while a handler is active propagates to an eligible caller. Handler
execution temporarily removes the failed block's implicit With receiver and restores it on
resumption. GoSub uses a separate bounded control depth (128 nested GoSub/handler entries).
Return without a matching GoSub reports error 3; Resume outside a handler reports error 20.
A subroutine that reaches the end of the procedure exits it rather than resuming its caller.

Labels used by GoSub/error-handler dispatch currently must be at procedure scope; jumping
into a nested structured block is refused. Control flow follows the existing AST statement
boundaries: loop closing tokens such as Next/Loop are not independent instructions. Recovery
from a failure in a compound header/increment follows that AST boundary. This is not a full
unstructured-control-flow implementation for every possible VBA program.

V14 adds [fixed-length strings, project events/interfaces and native registry calls](vba-language-v14.md). Still open in this track: binary record
layout/LenB/Get/Put/native marshalling, complete UDT/Variant interoperability, full enum
ambiguity/shadowing and constant-expression conformance, complete array parameter/Erase
semantics, and broader compile-time validation. Duplicate enum member names in a module are
refused. `VarType` on a direct record and built-ins without an implemented record contract
are refused rather than returning a fabricated value. Some declaration errors are detected
when the corresponding value/parameter is instantiated, rather than in an eager compiler pass.

V14 implements bounded project WithEvents/RaiseEvent, Implements and verified native Declare calls. Predeclared class instances,
full VBA numeric subtypes/precision, and complete language/library conformance remain future
work. UserForms, Excel objects, COM/ADO and platform acceptance retain their separate limits.

## Validation

Interpreter regression cases cover nested records/arrays, copy isolation, shared object
identity, ByRef fields/elements, persistent module/Static/class fields, malformed checkpoints,
allocation/recursion failures, typed enums, GoSub nesting, exact loop recovery and handler
error propagation. Engine tests run the actual interpreter process, check the sample's cell
values and one-step Undo, and verify failed runs restore both cells and persistent records.
The native editor test pauses inside GoSub, inspects a real record preview and resumes to the
expected cell values. The packaged VALIDATION.md records checks actually run for this build.

## Public specifications used

Clean-room implementation informed by Microsoft Learn's public VBA documentation:

- [Type statement](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/type-statement)
- [GoSub/Return](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/gosubreturn-statement)
- [Resume](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/resume-statement)
- [On Error](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/on-error-statement)
- [UDT parameters are ByRef](https://learn.microsoft.com/en-us/office/vba/language/how-to/user-defined-type-may-not-be-passed-byval)

No Office source, binaries or vendor UI artwork are included.
