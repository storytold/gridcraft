# VBA editor v25 — saved-workbook source recovery

Updated 2026-11-26 (America/Sao_Paulo). Native desktop only; no new dependency.
The desktop records local code-editor sessions every two seconds and flushes on
normal exit. Reopening the same saved workbook offers **Recover editor session**
or **Discard recovery** in the VBA workbench. Recovery is an explicit UI action.

The backup retains code-tab order, selected tab, unsaved source, the saved base
used for conflict checks, caret positions, breakpoint conditions/hit counts,
Watches and break-on-error preference. Buffers keep exact UTF-8 text. Recovered
source is a draft: it is not written into vbaProject.bin until the normal explicit
Save module command succeeds.

Recovery does not enable macros, run user code, evaluate a Watch, or restore a VM,
file handle, provider permission, COM object, database path, Immediate history or
native-call grant. The workbook's normal consent rules still apply.

## Identity, conflicts and persistence

- A canonical absolute file path identifies the workbook, never its display name
  or session-local uid. Save As starts another file identity. Renamed/moved files
  are not matched automatically.
- Recovered document-module bindings resolve against the currently open workbook.
  Missing/changed modules preserve the recovered text and set the existing conflict
  flag. Normal Save guards require review rather than overwriting external edits.
- Breakpoints are restored only when their saved module source still matches and
  their line remains executable. Hit counters from an old running session are not
  restored. Conditions and Watches are stored as text and evaluated only by an
  explicitly started debugging session.
- Existing dirty code/designer drafts block restoration; they are never replaced
  by another session. A force-close discard also forgets that document's recovery.
- The native settings folder contains `vba-editor.json`, separately from the XLSM.
  GRIDCRAFT_NO_PREFS disables reading/writing recovery, as it does other settings.
  Unix backup files are created with mode 0600. A complete temporary file is synced
  before rename; on write failure the previous file is retained. Directory syncing
  and a guarantee against sudden power loss are not provided.
- An unreadable/invalid backup disables writing for that startup, preserving the
  original for inspection. Errors surface through the app instead of silently
  overwriting a damaged backup. A stale temporary file also preserves the old copy.

## Bounds and remaining work

The entire JSON file is capped at 8 MiB, eight saved workbooks, 32 code tabs per
workbook, 1 MiB per source/base, 256 breakpoints and 64 Watches (1024 bytes each).
Validation rejects duplicate names/paths, invalid schema versions, oversized input,
invalid caret/line indexes and unknown fields before accepting any archive. Limit
failures retain the previous backup; entries are not silently evicted.

Untitled workbooks, moved files, text/binary UserForm designer edits, selection
ranges, undo stacks and docking layouts are not recovered in this increment.
Save the workbook to establish a stable file identity. Macros, form designers and
ordinary code editing keep their existing in-session behavior.

Persistence currently assumes one desktop process per settings folder. Multiple
simultaneous processes can overwrite the last completed backup; interprocess
merging/locking and a recovery-management browser are separate work. Web/WASM
builds remain supported, but do not use this native recovery file.

Tests exercise malformed-input atomicity, conflict detection, preservation of
current drafts, disk write failures and original synthetic XLSM reopen/restore
through the actual native egui interface. Windows builds are cross-compiled;
execution on an actual Windows installation remains a separate acceptance check.
