# VBA dynamic calls — v46

Updated: 2026-12-10. Current integration: runtime checkpoint 22; broker protocol 1. Use matching host, interpreter and broker binaries.

| Form | Implemented behavior |
|---|---|
| `CallByName(o, name, vbMethod, args...)` | Invoke a method by its string name |
| `CallByName(o, name, vbGet, indexes...)` | Read a property |
| `CallByName(o, name, vbLet, indexes..., value)` | Assign a value, including indexed COM properties |
| `CallByName(o, name, vbSet, indexes..., object)` | Assign an object reference or Nothing; COM uses PROPERTYPUTREF |
| `GetObject(, "Prog.ID")` | Attach with GetActiveObject; error 429 when no active registered object exists; never create as fallback |
| `GetObject("", "Prog.ID")` | Explicit creation through the existing CreateObject path; COM single-instance classes may return an existing instance |
| `GetObject(path)` | Bind an authorized existing file using its registered and authorized class |
| `GetObject(path, "Prog.ID")` | Bind with the explicitly authorized class; an alternative class must support IPersistFile.Load |

CallByName requires three arguments, accepts positional trailing arguments, and uses vbMethod=1, vbGet=2, vbLet=4, vbSet=8. It checks public visibility in project classes even when called inside that class and respects interface contracts. VBA.CallByName, VBA.GetObject and As VbCallType are recognized; a variable/module named VBA keeps its ordinary resolution. Host/ADO adapters retain their existing member surface and restrictions. This does not create members or implement complete type-library reflection.

## COM authority

The application command accepts, for example:

```json
{"progIds":["Excel.Application","Excel.Sheet.12"],"files":["C:/Temp/disposable.xlsx"]}
```

Files must already exist, be regular files, and canonicalize successfully. At most 32 are accepted; path text is bounded to 4096 bytes. File grants and class grants are independent and checked by both the document host and broker. Omitting files preserves the previous class-only configuration. Reconfiguration replaces the grants and releases the old process/handles. Workbook data cannot grant itself COM authority. Native COM remains Windows-only; portable tests identify their backend as test-fixture.

The Windows backend calls GetClassFile before file activation. An inferred class must match an approved ProgID's CLSID. Matching classes use CreateBindCtx/CreateFileMoniker/BindToObject; an explicitly approved alternative uses CoCreateInstance<IPersistFile>, Load and QueryInterface<IDispatch>. A failed Load never becomes a successful empty application. Bind operations can start external applications. GetObject supports existing regular files here; arbitrary service/network monikers, `!part` suffixes and class-specific non-IPersistFile loaders are outside this increment.

These grants control activation entry points, not all effects of an authorized COM server. External object/file effects are not rolled back with worksheet Undo; an external application can outlive its broker. The previous deadlines and process isolation remain in force.

## SDK and codec

The commit-pinned MIT WinSafe 0.0.29 fork exposes safe GetActiveObject/GetClassFile and indexed PUT/PUTREF wrappers. Variant::Nothing represents a null dispatch without cloning a null COM interface. Native FFI stays in this documented SDK dependency; application crates retain unsafe_code=forbid. See [the SDK provenance](../vendor/README.md), [migration audit](winsafe-migration.md) and [complete patch](../vendor/winsafe-gridcraft.patch) for the upstream delta.

The wire adds a distinct {"nothing":true} scalar. Indexed setters send their value first and reversed indexes to IDispatch, with DISPID_PROPERTYPUT and the explicit PUT/PUTREF flag. Arguments remain limited to 32; object handles remain document-scoped. SAFEARRAY, Null, Date/Currency/Decimal, VT_ERROR/Missing and ByRef/out are still outside the COM codec. Native interpreter types are independent of that transport restriction.

## Evidence and remaining acceptance

The focused native suite passed 458 tests (302 interpreter, 111 engine VBA, 15 file backend, 30 bridge). Synthetic protocol tests cover attach/create distinction, file/class grants, indexed PUT/PUTREF, Nothing, error propagation and identity. They do not prove Windows OLE/ROT behavior. Windows-only ignored acceptance tests cover RegExp, Dictionary PUTREF/Nothing, an already-running Excel and an explicitly supplied disposable file. Their executables were cross-compiled; native execution remains pending.

Public specifications consulted on 2026-12-10:

- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/callbyname-function
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/getobject-function
- https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-getactiveobject
- https://learn.microsoft.com/en-us/windows/win32/api/objbase/nf-objbase-getclassfile
- https://learn.microsoft.com/en-us/windows/win32/api/oaidl/nf-oaidl-idispatch-invoke

This is an implementation against the public contract, not a claim of complete Excel parity or differential acceptance against Office.
