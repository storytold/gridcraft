# Windows COM Automation bridge — v46

> Current v63 integration: matching GridCraft + craft-vba + broker, checkpoint 22. See [dynamic calls and file authority](vba-dynamic-v46.md). Earlier numbers below describe historical milestones.

Updated: 2026-12-10. Historical v8 foundation below; v46 adds active-object lookup, authorized regular-file binding, indexed PUT/PUTREF and Nothing.

Originally: 2026-11-09. Requires modified GridCraft and craft-vba, UserForms capability 8 and
runtime checkpoint schema 4. This adds a real Windows IDispatch backend, not a Linux emulation
of Windows and not a claim of complete COM, ActiveX, VBA or Excel compatibility.

## Design

| Component | Responsibility |
|---|---|
| craft-vba `Obj::Com` | typed logical references, scalar arguments, CreateObject/New, member/default-property dispatch and checkpoints |
| engine `vba::com` | per-document exact ProgID grants, logical/native ID translation, reachability, reset/revoke/close |
| vba-bridge `automation` | versioned bounded protocol and validation; portable tests use an explicitly synthetic backend |
| vba-bridge `automation_process` | persistent child, bounded pipe readers/writers and one two-second deadline covering both directions |
| apps/com-broker | Windows STA initialization, activation, invocation and release via safe WinSafe APIs; no interface/pointer crosses a process/thread boundary |
| UI workbench | authorize/revoke/query COM through engine commands, with accessible named inputs |

The Windows binary uses original crates.io WinSafe 0.0.29 plus added APIs proposed
in craft-libs' existing craft-win32 boundary, with SAFETY contracts. Application
crates retain `unsafe_code = "forbid"`. The former fork is
[historical](winsafe-migration.md), not an active dependency; see
[the current shared setup](vba-shared-migration.md). Native IDispatch objects stay on the main STA thread
of one broker per workbook. IUnknown identity deduplicates returned references inside that
broker; globally unique engine handle IDs prevent cross-document/expired reference reuse.
Native HRESULT/EXCEPINFO errors reach VBA Err. Unknown member failures may switch from property
get to method invocation; a provider exception is not retried as another operation.

## Authorization

The application command is:

```text
vba.com {"progIds":["VBScript.RegExp"]}
vba.comStatus {}
vba.com {"progIds":[]}
```

The same actions are in the workbench's **Windows COM automation** section. Grants require exact
ASCII ProgIDs (case insensitive), at most 32 entries and 128 bytes per entry; no wildcard,
remote server or moniker syntax. They are per document until close, are not stored in XLSM,
are excluded from recordings and cannot be granted by workbook command macros. Configure/revoke
resets variables, forms and native ADO connections. Reset/Disable Content closes broker objects
but preserves the explicitly configured grant; document close drops it. A changed project loses
checkpoint references on the next run.

A COM grant gives the selected object's automation surface, including objects it returns, the
local Windows user's permissions. It is **not** confined by the SQLite database file capability.
A granted filesystem, shell, database or Office object may access files/network or start other
applications through its own methods. No OS sandbox or per-member permission system is claimed.
No message/email sending is used by the supplied example or acceptance tests.

The application selects the broker executable from GRIDCRAFT_COM_EXECUTABLE, a sibling binary
beside the running executable, or PATH. Workbook data never selects it. Normal non-Windows
configuration returns an explicit unsupported-platform error; an application can deliberately
supply the synthetic broker for protocol tests, and status identifies it as `test-fixture`.

## Supported operations and example

```vb
Dim re As Object, hits As Object
Set re = CreateObject("VBScript.RegExp")
re.Pattern = "[0-9]+"
re.Global = True
Range("A1").Value = re.Test("Produto 42")
Range("A2").Value = re.Replace("Produto 42", "#")
Set hits = re.Execute("Produto 42")
Range("A3").Value = hits.Count
Range("A4").Value = hits.Item(0).Value
```

CreateObject and qualified New can activate approved registered classes. Root activation uses
local in-process/local-server contexts, not remote DCOM. Native Dictionary remains the existing
portable Rust implementation. ADODB creation normally selects the v7 SQLite adapter; an exact
explicit COM grant for the requested ADODB ProgID selects the real Windows class instead.
Versioned ADODB ProgIDs are preserved for that decision. This makes activation available, not a
claim that every provider/ADO call is supported by the current marshaller.

Properties, indexed property reads and methods accept positional Boolean, exact-range integer,
finite float, bounded string, Empty and same-document COM object arguments. Scalars and returned
IDispatch/IUnknown-as-IDispatch objects are supported. Default members use type-info member 0's
name when available, otherwise Item. TypeName currently reports IDispatch, not full type-library
class metadata. There is no custom IDispatch implementation for exposing GridCraft to external
COM clients. GridCraft's own Excel objects continue through its existing workbook command APIs.

Not yet supported: SAFEARRAY, Null, Date/Currency/Decimal and VT_ERROR/Missing marshalling,
ByRef/out arguments, named COM arguments, IEnumVARIANT/For Each, arbitrary monikers, remote activation, connection-point events,
WithEvents, type-library reference resolution and hosted visual ActiveX controls. Unsupported
calls fail explicitly; no success stub is used. Full native ADODB/Access/SQL Server compatibility
still needs those types and provider-specific tests. The portable SQLite adapter retains its
existing supported Null/array/ByRef behavior independently.

## Lifetime, bounds and failure

Successful checkpoints retain logical handles; temporary references are released after a run.
An unhandled error restores worksheet/runtime snapshots and retains only the old checkpoint's
COM references. **COM object state and external effects are not rolled back**, including after
worksheet Undo or macro cancellation. A process timeout/disconnect kills and reaps the broker
and invalidates its handles. It does not undo effects or promise to terminate external servers
that a COM object started; applications such as Office may require an explicit Quit call.

Limits: 128 objects per document/broker, 32 call arguments, 128-byte member names, 64-KiB text,
1-MiB request/reply frames, a two-second pipe/COM deadline and 100,000 messages per broker. JSON
integers are limited to ±(2^53−1); nonfinite numbers and nested/array arguments are rejected.
An object-budget/result-conversion error may follow an external action; no distributed atomicity
is claimed. The broker process isolates native crashes from the workbook process, but does not
bound allocations inside arbitrary third-party COM servers. The UI can pause for the bounded
host-call deadline; SQL/COM are not fully asynchronous integrations.

## Build and acceptance

On Windows, build GridCraft and the matching broker together:

```sh
cargo +1.95.0 build --workspace --all-targets
GRIDCRAFT_WINDOWS_COM_REQUIRED=1 cargo test --locked -p gridcraft-com-broker --test windows
```

The second command requires both registered VBScript.RegExp and Scripting.Dictionary
classes for the scripting-provider acceptance cases. It creates the real Windows
class, sets Pattern, tests/replaces text, obtains the native MatchCollection and reads a Match.
The class is optional on some Windows installations. Same-process DLL providers must match the
broker architecture. No provider/Office installation is bundled or downloaded by the app.

Linux tests cover the real Rust pipe client/server, permission denial, handle lifetime and an
actual craft-vba subprocess with `test_broker`; that fixture is not evidence of Windows COM
execution. Windows-target cargo check/clippy validate the platform implementation's APIs and
borrowing. Read the package VALIDATION.md for exactly which checks ran, including whether the
real Windows acceptance test was available. No native Windows execution is inferred from a
cross-target build.

Public references: [IDispatch](https://learn.microsoft.com/en-us/windows/win32/api/oaidl/nn-oaidl-idispatch),
[WinSafe safe IDispatch API](https://docs.rs/winsafe/0.0.29/winsafe/struct.IDispatch.html).

Optional Windows acceptance resources are reported as skips by the harness.
Use `GRIDCRAFT_WINDOWS_COM_REQUIRED=1` for registered scripting providers,
`GRIDCRAFT_EXCEL_REQUIRED=1` with `GRIDCRAFT_TEST_RUNNING_EXCEL=1` for an already
running Excel instance, or `GRIDCRAFT_COM_FILE_REQUIRED=1` with the documented
disposable file/ProgID inputs. Missing required resources or invalid flag values
fail setup; an ordinary Linux run does not count these as passed tests.
