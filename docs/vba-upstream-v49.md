# VBA v49 — upstream synchronization

The standalone VBA bundle now integrates GridCraft `main` at `894b418bf24f4366c83e35a964567c876cfe6df1` (workspace 0.20.0), from the saved v48 source (workspace 0.16.0). This includes main-line work after the v0.20.0 release tag. See `../../UPSTREAM-v49.json` for exact revisions and the inferred ancestry of the old source ZIP. Runtime checkpoint remains **22**.

The update retains the external interpreter, host object bridge, editor/debugger, text/native form subset, ADO/COM adapters, events, multiple workbooks, chart objects and v48 file locks. It incorporates the new core implementations; it does not duplicate native spreadsheet features as parallel implementations.

## Compatibility ports

- December 19 refresh: keep the upstream Region-aware formula evaluator. Workbook defined names now use the upstream mutation guard on VBA sheet transfers, and VBA-created names retain their visibility. Custom table styles and indexed palettes are both emitted, and black-and-white printing coexists with inactive scaling dimensions.

- XLSX adapters follow the current craft-libs codecs. Workbook/worksheet code names, DrawingML chart names, literal series names, indexed palette colours and inactive Fit To dimensions remain preserved.
- Native table/chart insertion initializes session identity fields. Stored VBA object references continue to use identities rather than rebind by position.
- PrintOut/PrintPreview use the current fallible PDF renderer, retain page interval selection and propagate missing Arabic-font notices. Native printer destination settings replace the old printer field.
- The current deferred Save Loss/Save As flow and CloseDecision window lifecycle retain editor draft guards and VBA BeforeSave/BeforeClose handling.
- Atomic VBA saves use the current pinned-directory save implementation and retain the exact output file handle. Native write-reservation sources remain protected after Save As; ReadOnly follows the current destination.
- VBA file grants apply automation read/write roots and capability-relative opens. File-backed SQLite ADO cannot use pinned directory handles and is unavailable while automation roots are in force; in-memory ADO remains available. Ordinary desktop grants are unchanged.
- The compatible-open Windows record-lock fix is restored: opening a second channel does not probe/lock the whole file when only record/byte locks are in use.

The Windows printing build needs the patched hayro-syntax provided by the same craft-libs revision. Cargo ignores dependency workspace patches, so both standalone workspace roots pin it directly. No change to the Cargo registry cache is required.

## Scope

This is a synchronization of the existing VBA layer with the current native core. It does not complete VBA language or Excel object parity. Native PivotTable functionality is present upstream; PivotCaches/PivotTables **VBA** APIs remain a separate gap. Regional text/conversion behaviour, the remaining nested-label control-flow cases, host DoEvents, richer chart APIs and full COM/Windows/Excel acceptance also remain separate work.

Validation evidence and build limitations are recorded in `../../VALIDATION-v49.md`; old version reports are historical.
