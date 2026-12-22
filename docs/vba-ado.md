# Native ADO / SQLite adapter (v7)

> Current v30 installation: matching GridCraft + craft-vba, documentEvents 2, debugger 4, UserForms 14, checkpoint 13. See [event scope and limits](vba-events-v30.md); earlier numbers below describe historical milestones.

Updated: 2026-11-09. Requires both modified builds, UserForms protocol 8 and runtime checkpoint
schema 4. This implements an ADO-shaped **SQLite provider** in safe Rust. It does not activate
Windows COM, load OLE DB/ODBC drivers, access remote databases or provide complete ADODB parity.
SQLite is bundled with the native engine; WASM keeps file round-trip support without this runtime.

## Objects and mapping

| VBA entry point | Interpreter | Native engine |
|---|---|---|
| `CreateObject("ADODB.Connection")`, `New ADODB.Connection` | typed opaque `Obj::Ado` | document-owned SQLite connection, `rusqlite` |
| `ADODB.Command` | host reference, named arguments and ByRef outputs | SQL text plus input parameters, bound through SQLite, never interpolated |
| `ADODB.Recordset` | persistent handle | bounded immutable row snapshot with mutable cursor |
| `.Fields`, `.Fields("name")`, `rs("name")` | collection/Field handles | case-insensitive name or zero-based index; Field.Value reads current row |
| `.Parameters`, `.CreateParameter`, `.Append` | collection/Parameter handles | named/positional scalar input parameters; creation does not append |
| `.Errors` / `Err` | standard interpreter error handler | bounded provider error, Number/Description/Source/SQLState |
| `.GetRows` | zero-based two-dimensional VBA array | field-first dimensions: `a(field, record)`; suitable for `ListBox.Column = a` |

Connection/Recordset/Command version suffixes `.2.8` and `.6.0` are accepted as aliases for this
adapter, not as claims of implementing those Microsoft library versions. Project classes retain
priority over unqualified built-in names. Unknown automation classes and remote CreateObject
requests fail explicitly.

## Authorization and lifetime

The person chooses a database in the VBA workbench's **ADO / SQLite database** panel, or the
trusted application calls:

```text
vba.database {"path":"/absolute/path/products.sqlite","writable":true,"create":true}
vba.databaseStatus {}
vba.database {"path":null}
```

Read-only and no-create are the defaults. `:memory:` creates a separate ephemeral database per
open Connection. `vba.database` requires an explicit path/null, is excluded from recordings and
is denied to workbook command macros. Workbook strings cannot authorize paths. Selection checks
a regular existing file, or an existing parent directory when explicitly creating. Opening uses
SQLite's no-follow flag. A process with permission to replace filesystem directories is outside
this capability's threat model; this is not an OS sandbox. SQLite may use its normal journal
sidecars adjacent to the authorized database.

An empty Connection.Open string uses the selected capability. `Provider=GridCraft.SQLite`,
`Provider=SQLite`, and legacy `MSDASQL` plus `Driver={SQLite3 ODBC Driver}` spellings are accepted;
this still uses bundled SQLite directly. Data Source/Database must name the selected database.
Other drivers/providers/options, credentials and remote servers are rejected. Authorization is
per document until close, is never written into XLSM, and changing/revoking it resets runtime
objects and forms. Reset/Disable Content closes objects but retains the explicit database grant;
close removes both. Editing a project invalidates checkpoints; the next run discards unreferenced
objects. Runtime handles cannot cross documents or point to a different reused object ID.

Host objects outlive the short interpreter process only while reachable from a successful
checkpoint, including ownership edges from Commands to Parameters/Connections and Recordsets
to Connections. Local-only objects are collected on completion. Closing a Connection also closes
its associated snapshots. `Set cn = Nothing` releases the reference; actual closure follows
checkpoint reachability, rather than emulating every COM reference-counting edge.

## Supported API

- Connection: Open/Close, State, ConnectionString, Provider, Version, CursorLocation, Mode,
  CommandTimeout/ConnectionTimeout, Execute, BeginTrans/CommitTrans/RollbackTrans, Errors;
  OpenSchema(adSchemaTables) returns local table/view metadata.
- Execute returns a Recordset for row-producing SQL and Nothing for nonqueries/adExecuteNoRecords.
  RecordsAffected is copied back through positional or named **ByRef** arguments. SELECT reports
  -1; DML reports the SQLite direct affected-row count. Each Execute accepts one SQL statement.
- Commands: ActiveConnection object, CommandText, CommandType(adCmdText/Table/Unknown),
  CommandTimeout, Execute, CreateParameter and Parameters.Count/Append/Item/Delete/For Each.
  Execute also accepts a bounded array of positional scalar parameter values.
- Parameters: Name, Value/default value, Type, Direction, Size. Only adParamInput; text requires
  a positive Size before Append/Execute. Integer ranges and numeric/Boolean/text types are
  checked; Null is preserved. Currency/Decimal use numeric SQLite values, not fixed decimal
  arithmetic; Date uses the VBA/OLE serial value, with no automatic SQL timestamp conversion.
- Recordsets: Open (read-only SQL), Close, State, Fields/Item, EOF/BOF, RecordCount, MoveNext,
  MoveFirst/Last/Previous/Move, GetRows, CursorType/Location, LockType, Source, ActiveConnection,
  AbsolutePosition and Bookmark. Forward-only is the default; static snapshots support backward
  navigation/bookmarks/counts. Keyset/dynamic requests are substituted with static cursors, and
  the returned CursorType reports 3. All snapshots are read-only, LockType=adLockReadOnly.
- Fields: Count/Item/For Each; Field.Name, Value, Type (adVariant), DefinedSize/ActualSize (text
  character length only). SQLite dynamic storage does not provide full ADO declared metadata.
- Errors contains the latest connection/provider error; Clear removes it. Generic SQLState is
  HY000; errors are not a full OLE DB diagnostics chain.

## Transactions and failure

BeginTrans returns nesting depth; up to eight levels use private savepoints. CommitTrans and
RollbackTrans affect the innermost level. Each SQL statement has a private savepoint: conversion,
query/memory-limit, interruption and result-budget failures roll back that statement. Raw SQL
BEGIN/COMMIT/SAVEPOINT is denied, so macros cannot release the private savepoints.

On an unhandled macro failure, interpreter crash or UI cancellation, the engine rolls back all
**still-open** ADO transactions for that document. Already committed/autocommitted database
changes remain. Worksheet Undo restores cells only. No distributed transaction is claimed.
Host cursor/error/property state is external state and is not rewound with a previous workbook
checkpoint. Use explicit transactions and commit after the work which may fail.

## Bounds and blocked escapes

Per document: four open connections, 128 objects and 8 MiB conservatively charged object/snapshot state. Per query:
64 KiB SQL, 256 parameters, 64 columns, 10,000 records, 100,000 cells, 4 MiB conservatively
charged escaped result data, 64 KiB per text value and 256 bytes per column name. Host request
limit is 1 MiB; nested/cyclic array parameters are refused before copying. Integer transport is
limited to ±(2^53−1), floats must be finite, BLOBs are refused.

Queries have a two-second deadline, a two-million-VM-instruction budget and a 200 ms lock wait.
Timeout properties may reduce the deadline; zero/infinite is not supported. SQLite expression,
parser, VM program, schema, attached-database, worker and allocation-relevant limits are applied.
New writable databases are limited to 64 MiB of pages; existing larger files cannot grow their
page count. This does not cap temporary memory/disk usage for every SQLite algorithm or journal.

ATTACH/DETACH, extension/file-evaluation functions, virtual tables, triggers created by SQL,
unknown authorizer actions and unapproved PRAGMAs are denied. There are no extension-loading,
custom-function, virtual-table or arbitrary native-library features enabled. The database is a
trusted selected input handled by upstream SQLite, not a generic interpreter escape route.

## Open compatibility work

General COM/IDispatch, ACE/Jet/Access/SQL Server, real ODBC/OLE DB drivers, stored procedures,
output parameters, BLOB streams, exact Decimal/Currency and complete metadata remain unsupported.
Updatable Recordsets (AddNew/Update/Delete), batch/disconnected updates, Filter/Sort/Find/Requery,
provider events, async SQL and complete ADO error/type/cursor semantics remain open. Use bound
Command INSERT/UPDATE/DELETE for CRUD. Standalone FRX/container/ActiveX work, printing, full
language/Excel model parity and real-PDV/Windows acceptance remain separate mission tracks.

Synthetic native tests exercise real SQL, temporary files, capability denial, parameter injection,
ByRef outputs, retained handles across interpreter processes, field-first arrays/ListBox loading,
transactions, rollback on errors/cancel, read-only files and the separation from worksheet Undo.
The original PDV and Windows COM providers have not been tested.

Public API references: [ADO CreateParameter](https://learn.microsoft.com/en-us/sql/ado/reference/ado-api/createparameter-method-ado),
[ADO GetRows](https://learn.microsoft.com/en-us/office/client-developer/access/desktop-database-reference/getrows-method-ado),
[rusqlite](https://docs.rs/rusqlite/0.41.1/rusqlite/),
[SQLite authorizer](https://www.sqlite.org/c3ref/set_authorizer.html).

The v8 [Windows COM bridge](vba-com.md) adds approved IDispatch activation/invocation. Its limited marshalling and Windows acceptance are separate from the portable SQLite adapter.
