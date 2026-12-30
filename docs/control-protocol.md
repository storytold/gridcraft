# GridCraft control protocol

Start the desktop app with a control port:

```sh
gridcraft --control 7979            # or GRIDCRAFT_CONTROL_PORT=7979
```

## One server for scripts and agents

GridCraft serves its control channel with the framework's control server
(`craft_automation::server`), the same one every Craft app uses. It runs in two ways:

- `--control PORT` (or `GRIDCRAFT_CONTROL_PORT`) starts it for the whole run, on `127.0.0.1:PORT`.
- While the ArtCraft Launcher's AI agents switch names GridCraft, the window starts and stops it
  by itself and publishes the port in `agent-connection.json` in the settings folder
  ([`mcp.md`](mcp.md#agents-in-the-open-window)). `--control` takes precedence for the run.

Both take the same requests and methods (below), and both confine file commands: to the agent
folders (File › Options › Agents, or `Documents/ArtCraft/Agents/GridCraft`), or for `--control` to
`--automation-read-root DIR` / `--automation-write-root DIR` when the launch names them. A
screenshot's `path` must lie in the write folder, and requests can't change the agent settings
(`options.agents`). A request line is at most 1 MiB and a reply at most 8 MiB.

## Authentication

The port is reachable by every program on the machine, so every connection must prove it knows
the app's token. **There is no way to turn this off.**

- The token (64 hex characters) is in `agent-control.token` in the settings folder (`%APPDATA%\GridCraft`,
  `~/Library/Application Support/GridCraft`, `~/.config/gridcraft`), created on first use and readable
  by its owner only. Or choose it: `GRIDCRAFT_CONTROL_TOKEN=…` (preferred) or `--control-token …`
  (visible in the process list), 64 hex characters.
- The challenge handshake: `{"id":1,"method":"auth.challenge","params":{"clientNonce":"<64 hex>"}}`
  is answered with `{"serverNonce","serverProof"}`. The client checks the proof (HMAC-SHA256 keyed
  by the token), then sends `{"id":2,"method":"auth","params":{"proof":"…"}}`. The token never
  crosses the wire, and a client learns that the server holds it before revealing anything derived
  from it. The one-line `{"method":"auth","params":{"token":"…"}}` is accepted too.
- No method is answered before authentication; a refused connection gets
  `{"ok":false,"error":"authentication required"}` and is closed.
- `gridcraft-cli send` and `gridcraft-cli mcp` always use the challenge, with
  `GRIDCRAFT_CONTROL_TOKEN` if set, else the token file. A connection lost during a request is never
  sent again: the request may already have run.

## Requests

Then send newline-delimited JSON (after authenticating). Every request line gets one reply line:

```json
{"id": 1, "method": "engine.execute", "params": {"command": "cell.set", "params": {"cell": "B2", "input": "=SUM(A1:A9)"}}}
{"id": 1, "ok": true, "result": {"cell": "B2", "value": "45"}}
```

Errors come back as `{"id": …, "ok": false, "error": "…"}`. Asynchronous work that
finishes later than the reply (a `ui.screenshot` capture) adds its own `request` token to
the reply so the client can match it; a capture that completes after its 8 s deadline returns
the timeout error and writes no file.

A line that is not a JSON object with a string `method` (an HTTP request, text that isn't JSON,
bytes that aren't UTF-8, a line over 64 MiB) gets one error reply and the server closes the
connection; nothing sent after it runs. Blank lines are skipped.

## Methods

| Method | Params | What it does |
|---|---|---|
| `engine.execute` | `{command, params, window?, doc?}` | Runs any engine command (see `engine.commands` or `gridcraft-cli commands`) in the active window, or in the window named by `window` (a window id) or `doc` (a workbook id: its most recent window). The active window stays in front afterwards unless the command itself switches windows. `edit.goTo`, `edit.goToSpecial`, `selection.set` and `selection.move` scroll the active cell into view, as Go To does in the window |
| `window.list` | | The open windows: `[{window, doc, index, title, dirty, active, hidden}]`. `title` is the workbook name, or "Book1:1", "Book1:2"… when a workbook has several windows; `index` is the workbook's position among the open workbooks |
| `engine.commands` | `{search?}` | Every command: id, label, ribbon path, shortcut, params doc, enabled; `search` keeps those whose id, label or ribbon path contains it (case-insensitive) |
| `engine.journal` | | Commands run so far (replayable; a command that runs other commands, like Subtotal, is one entry; a Run Script entry carries its steps inline as `commands`). Passwords (`password`, `…Password` params) are left out, so a replayed Protect Sheet has no password. Capped at 10,000 entries and 64 MB (serialized); past either cap the oldest entries go |
| `document.inspect` | | Workbook summary: sheets, used ranges, tables, charts, names, selection, undo labels |
| `sheet.read` | `{range?, sheet?, formulas?, formatted?}` | Values (or formulas / displayed text) of a range |
| `cell.get` | `{cell?}` | One cell: value, formula, displayed text, style, merge, comment, link |
| `ui.inspect` | | UI state: ribbon tab, editor (`python` is true in Python mode; a draft in Python mode or of a Python cell's code has `text` null (a draft typed over a Python cell holds only what was typed and is shown) and `hidden` true while that cell's code is hidden on a protected sheet, or once the draft's sheet is gone; the sheet is found by its identity, whatever was inserted, deleted or moved before it), open dialog, Backstage page, message, selected object, grid rect, scroll, perf, `windows` (as `window.list`) and `activeWindow` |
| `view.scrollTo` | `{x?, y?}` | Set one or both finite absolute scroll offsets in the active sheet of the active window without changing its selection or draft. Omitted axes keep their offsets. Uses the unzoomed coordinates reported by `ui.inspect.scroll`. The origin is the start of the scrollable grid in sheet views and the start of the page desk in Page Layout, where offsets include margins and gaps. Negative offsets clamp to zero, and the grid clamps the upper extent when it renders. Returns `null`. Read `ui.inspect` after a rendered frame for the effective offsets. |
| `ui.object.select` | `{id?, kind?}` or `{objects: [{kind, id}...]}` | Selects a floating object on the active sheet and replies `{selected, rect}`, the rect in window points; `objects` selects several at once, takes precedence over `id`, and replies `{selected: [...]}`; omitting both `id` and `objects` (even when `kind` is supplied) clears the selection and replies `null` |
| `ui.click` / `ui.drag` / `ui.move` | `{x, y, toX?, toY?, button?, count?, shift?, cmd?, alt?}` | Real pointer input in window points; refused with an error if it would leave more than 10,000 synthetic events or 8 MiB of synthetic input queued (pointer, key, text and move events share this budget) |
| `ui.cell.click` / `ui.cell.drag` | `{cell}` / `{from, to}` | Pointer input at a cell's centre (works in point mode while editing); same shared queue limits |
| `ui.key` / `ui.text` | `{key, shift?, cmd?, alt?, ctrl?}` / `{text}` | Keyboard input (typing in the grid starts editing); same shared queue limits, and one `ui.text` string may be at most 1 MiB |
| `ui.edit.begin` / `ui.edit.text` / `ui.edit.commit` / `ui.edit.cancel` | `{text?}` / `{move?: down\|right\|up\|left\|none}` | Drive the cell editor |
| `ui.ribbon` | `{tab}` | Switch ribbon tab |
| `ui.dialog` / `ui.dialog.set` / `ui.dialog.confirm` / `ui.dialog.cancel` | `{name}` / `{field, value}` | Open, fill in and confirm dialogs; `confirm` runs the dialog's command with the same parameters as its OK button. `confirm` applies to a dialog whose OK runs a command (Solver, Data Analysis, the form dialogs); a dialog that presses its own OK, such as Goal Seek, answers `this dialog has no OK command; drive it with its own commands` and is driven with that command (`data.goalSeek`). That command does not go back to the dialog's sheet: after another sheet was shown, read the fields (`ui.inspect` reports the dialog's `values`), `cancel` the dialog (which shows its sheet again), then run `data.goalSeek` with those values, so references without a sheet name mean the dialog's sheet. Once the dialog's own sheet is deleted, `cancel` leaves the sheet shown as it is and replies `{"sheetDeleted": true}` (the sheet is found by identity, so a new sheet given its name does not count); the script then stops instead of running `data.goalSeek`, whose references without a sheet name would mean the sheet shown. A dialog with reference boxes (RefEdit) goes back to its own sheet, the one shown when it was opened (a sheet shown later, before any pick, does not take its place): `cancel` puts the selection from before picking back; `confirm` puts it back before the command runs (so references without a sheet name mean the dialog's sheet). Both fail, with the dialog left open, when a text-box draft on the picked sheet cannot be saved (its worksheet is no longer the active one), and `confirm` also once the dialog's sheet was deleted; the window's own Cancel closes the dialog in that case and shows the reason. |
| `ui.pythonMode` (via `engine.execute`) | `{on?}` | Python mode on the active cell, in the formula bar (an edit in progress keeps its text); `on: false` turns it off; without `on` it switches. A start that is refused (a locked cell on a protected sheet, a cell or draft inside another cell's spill, code hidden on a protected sheet) is an error with the reason. Opens no dialog |
| `ui.backstage` (via `engine.execute`) | `{page?: home\|new\|open\|info\|saveAs\|print\|export\|options\|account\|close}` | Open the File tab's Backstage view on a page, or close it (`ui.inspect` reports the open page as `backstage`) |
| `view.setTabStripRatio` | `{ratio: number}` | Set the share of the active workbook's bottom bar reserved for worksheet tabs and New sheet. A finite ratio is clamped like the splitter drag. The setter requires a rendered splitter. It clamps once after layout of the same window and workbook, then repaints. The selection and editor stay in place. After repaint, read `ui.inspect.tabStripRatio` for the actual share, including the default layout, or `null` when there is no rendered splitter. |
| `ui.screenshot` | `{path?}` | PNG of the window (base64 when no path). Animations are settled first: the picture shows the final state. On the native app it works while hidden or occluded when the platform still reports the current content size (the request asks for a hidden paint); a minimized window has no capturable size, so its request stays queued until the window is restored and otherwise reports the 8 s timeout. In a **hidden browser tab** the web runner does not implement that paint request, so the capture waits until the tab is shown again or reports the 8 s timeout. Up to 4 outstanding requests; retained images are limited to 128 MiB each and 256 MiB in total (each request reserves the largest image the ±1-pixel rounding rule can retain), one capture's transient encoding working set to 256 MiB, a base64 reply to 64 MiB, and retained images plus one capture's encoding working set to 512 MiB; a request that would exceed a budget is refused without evicting earlier ones. See [Screenshot budgets](#screenshot-budgets). A resize/DPI/zoom/visibility/occlusion change during capture is retried within the bounded retry budget or reported instead of saving stale pixels; the identity intentionally includes zoom and occlusion even though the expected physical size may be unchanged, so a capture never crosses layout generations. Every reply — success, refusal or timeout — carries the request `token` as `request` |
| `ui.set` | `{dark?, formulaBar?, ribbonCollapsed?, animations?}` | UI preferences (`formulaBar` runs `view.formulaBar`) |
| `ui.resize` / `ui.focus` | `{width, height}` | Window control |
| `app.open` / `app.save` / `app.quit` | `{path, password?}` / `{path?}` | Files and lifetime. `password` opens a password-protected workbook; without it, such a workbook returns an error (never a dialog) |

### Screenshot budgets

`ui.screenshot` keeps up to four requests outstanding. Each admitted request reserves the largest
image the ±1-pixel rounding rule can retain: 128 MiB per image and 256 MiB in total across
requests, and a request that would exceed a budget is refused without evicting earlier ones.
Encoding is bounded separately: one capture's transient working set may be 256 MiB (the larger of
the retained image plus its RGBA copy, or, for a base64 reply, the image plus the PNG stream plus
the encoded text), the base64 reply itself may be 64 MiB, and retained images plus one capture's
encoding working set may be 512 MiB. Base64 text counts toward the encoding working set, so a
large pathless capture can be refused there or by its base64 length even when its retained image
fits. `path` writes the PNG to a file instead of returning base64 text and so avoids those two
base64 costs, but it does not bypass the per-image, aggregate, encoding-working-set or peak
limits.

Any other method name that is a command id (e.g. `home.bold`) runs that command. Its params may
include `window` or `doc` to run it in that window, as with `engine.execute`; the window commands
(`window.*`, `view.newWindow`, `view.hideWindow`, `view.unhideWindow`, `view.switchWindows`) read
them as their own parameters.

`ui.inspect` reports the selected floating objects as `selectedObjects: [{kind, id}...]`, and
`selectedObject: {kind, id}` (or `null`) when exactly one is selected, where `kind` is `chart`,
`image`, `shape`, `equation`, `slicer` or `control` (a form button, slider or spin
button); the same names go in the `kind` parameter
of `object.delete`, `object.move`, `object.setAnchorMode` and the `arrange.*` commands.
`object.duplicate`, `object.copy`, `object.delete` and `object.move` also take
`{objects: [{kind, id}...]}` to act on several objects at once; the ones that change the
workbook (`object.duplicate`, `object.delete`, `object.move`, and `object.copy` with
`cut: true`) do so as one undo step, while a plain `object.copy` only fills the clipboard.
`object.paste` pastes what `object.copy` copied; a cut pastes once. Inside a workbook
macro, and as a command button's command, `object.paste` pastes only objects copied
from that workbook, never whatever another workbook last copied, and a copy or
clear made inside one cannot discard another workbook's pending or suspended
cut, or invalidate the recovery of a completed paste between two other
workbooks, either — including an unsaved insertion whose payload only the
destination's record still holds. A cut whose paste another workbook saved
and then undid pastes elsewhere only once that workbook saves the removal,
so the transfer never lands durably in two files; closing it without saving
the removal instead restores the saved insertion and consumes the cut.
Saving a destination whose cut originals are back in their workbook is
refused in the full-fidelity formats, XLSX and JSON, while its insertion
is absent from its saved state, until the pasted copy is deleted or the
originals are cut again; a destination that already saved its insertion
before the originals came back can save again, and the source side is
guarded instead. Saving the source with the originals back beside a
saved insertion is likewise refused in XLSX and JSON until the originals
are deleted, or the destination deletes its copy and saves that removal
— deleting the destination copy alone does not release it, and reopening
the destination file to delete the copy and save the removal there
releases it just as saving the removal before closing did. CSV and
web-page saves are not refused, as they carry no floating objects; a PDF
is exported as a print, not saved. Closing the source while its saved
file still holds the originals is likewise refused while a destination
already saved the insertion, even after that destination has closed.
`file.saveBytes` with `acknowledge: true` tells the engine the host
delivered the encoded workbook as a saved copy (a browser download): a
cut insertion those bytes hold claims its transfer like a saved
destination, so undoing the paste does not redirect the cut beside the
downloaded copy, and discarding the destination does not return the
payload; encoding without the acknowledgment records nothing. A host
whose delivery may still be cancelled — the browser save picker —
passes `prepareAcknowledge: true` instead and answers for the returned
`acknowledgment` token with `file.acknowledgeSaveBytes`
`{acknowledgment, delivered}` once delivery is known: only a completed
delivery claims the insertion the encoded bytes held, and cancelling
the picker leaves no claim and the transfer recoverable. A macro step
or command button can encode the workbook but cannot acknowledge or
prepare an acknowledgment: acknowledging delivery is the host's
assertion, and a macro's returned bytes are discarded. Saving a
destination to a different file keeps the first file's claim while it
still holds the insertion, so saving the removal to the new file does
not redirect the cut beside the old one. Closing an
unsaved destination returns its cut payload even when a cell copy is
current: the payload queues behind that copy, preserving it, and
`edit.clearClipboard` — Escape, ending the cell copy — promotes the
recovered cut; pasting an ordinary cell copy leaves it current and the
cut still queued, and a later `edit.copy` or `edit.cut` discards the
queue, as a new copy replaces the clipboard it waits behind. A pasted button's macro installs without its keyboard
shortcut, which was assigned only in the source workbook; a button whose
macro the source workbook does not define never binds to a same-named
macro in the destination — it is pointed at a fresh name no macro
defines, so its binding stays unresolved. A cut made inside a
macro run that is still open (paused in the debugger, say) pastes into another
workbook only once that run commits. An
equation is a shape too, so its id works under `shape`, and naming it
under both kinds in one `objects` list names it once; a plain shape's id given as `equation`,
a `kind` that is present but not one of these names (`null` included), or an id of no object of
the kind, is an error. `arrange.align` and `arrange.group` check every id in `ids` the same way;
with fewer than two ids they change nothing.
Form controls are worked with `control.setValue` and `control.press`, and listed by `control.list`.
`object.move` and `chart.set` cap `width` and `height` at 10,000 points, or at the object's
current size when a file made it larger: such an object keeps its size when it is moved and
shrinks by what a resize asks, but does not grow further.
`selectedChart` remains for existing clients: the id when the selection is a chart, otherwise
`null`. With an object selected, `ui.key {key: "Delete"}` (or Backspace) deletes the object
instead of clearing cells, and Escape clears the selection.

### Windows

Every open workbook has one or more windows; View › New Window (`view.newWindow`) adds another
on the same workbook, and saving from any of them saves that workbook. Each window has its own
selection, active sheet and scroll position; switching windows never marks the workbook as
changed. `window.activate {window}`, `view.switchWindows {window}` and `view.unhideWindow
{window}` bring a window forward; `window.close {window?, force?}` closes one (the workbook
closes with its last window, asking about unsaved changes unless `force`); `file.close` closes
the active window, or with `{document: true}` the workbook and all its windows.

Use `engine.execute` with `{command: "view.theme", params: {mode: "system"}}`
to choose the display theme; `mode` accepts `"system"`, `"light"`, or `"dark"`.
System follows live OS appearance changes and falls back to Light when the platform supplies no preference.
The saved choice remains System; new users still start in Light. The legacy
`view.darkMode` command and `ui.set {dark}` select a fixed Light or Dark theme.

`{command: "view.animations", params: {on: false}}` turns motion in the UI off (the selection
outline then jumps to a new selection instead of gliding there); without `on` it toggles. It is
the View ▸ Animations checkbox, saved with the other UI preferences and on by default.

`{command: "app.language.set", params: {language: "ja"}}` switches the interface language
(`code` is accepted as an alias for `language`); `app.language.english` and
`app.language.japanese` are shortcuts. `engine.commands` lists every code it takes (`en`, `es`,
`zh`, `ja`, `ko`, `ru`, `pt`, `de`, `cs`, `fr`, `sr`), as does the error for an unknown one. Only
interface chrome is translated, never command ids or document text. The choice is saved in `ui.json`; with nothing saved the desktop app follows the
system language.

`{command: "file.open", params: {path: "Secret.xlsx", password: "…"}}` opens a password-protected
workbook (Agile or Standard encryption). Without `password` it returns an error containing
"is password-protected. Enter its password to open it." and never opens a dialog; a wrong
password returns "The password is incorrect." The password is left out of the journal and never
quoted in an error. The opened workbook has no save path, so Save asks where to save it, without
the password, and never replaces the encrypted original.

For a headless equivalent (no window), use `gridcraft-cli mcp` or `gridcraft-cli run`;
see [`mcp.md`](mcp.md) and [`cli.md`](cli.md).

### Region and date-text recalculation

Start with `gridcraft --region it-IT --control 7979 book.xlsx` to select the region
before the first recalculation for this launch, without overwriting the saved preference.
`app.region` queries the effective region or deliberately replaces it and updates the saved choice.
Use `{"region":"auto"}` to restore the host default. The `group` response is empty when no grouping
mark is configured. The command does not change the canonical grammar used by automation:

```json
{"id": 2, "method": "engine.execute", "params": {"command": "app.region", "params": {"region": "it-IT"}}}
```

Empty params or `{"region":null}` query it. The result contains `region`, `name`,
`decimal`, `group`, `dateOrder` (`MDY`, `DMY`, `YMD`), `shortDate`, `longDate` and
`available` tags. Unknown tags or non-string values return an error without changing it.

Changing it recalculates `DATEVALUE`, `TIMEVALUE` and their dependents in every open
document. It preserves each document's clean/dirty state and is not an undoable edit;
undo/redo and undo-group rollback retain the current session region. Region-only changes
inside a group create no undo step. Rollback restores the original clean/dirty state unless
a workbook save inside the group established a different save point. It does not refresh PivotTables: execute
`data.refreshAll` separately to rebuild reports from the recalculated source formulas.

This bridge uses the shared Region/parser from #1524 and `region-typed-input`. It does
not change programmatic `cell.set`/`range.setValues` input, which remains canonical en-US.
The default is `auto`: the desktop follows the system's regional format, and a session
without a host region (headless, or the browser without one) uses en-US. The region is
independent of UI language.

### Native printing

Desktop `engine.commands {"search":"print"}` (and connected MCP `list_commands`)
lists `ui.printSettings` and `ui.printSubmit` with their parameter and result fields.

`engine.execute` can call `ui.printSettings` with `{}` to inspect the printer list, selected
printer, copies, duplex, grayscale, discovery/submission status and backend receipt/error.
`{"refresh":true}` starts background discovery; poll the same command until `discovering` is
false. Set `printer` to a discovered name, integer `copies` from 1 to 999, `duplex` to
`printerDefault`, `off`, `longEdge` or `shortEdge`, and boolean `grayscale`. `from` and `to`
are the Print view's page range (Pages … to …) of the active window, or of the window named by
`window` or `doc`, as each window keeps its own: whole page numbers from 1, counted over the
whole print job in sheet order, or `null` to clear a bound; the result reports both. Invalid updates are rejected without changing earlier
settings. `ui.printSubmit` explicitly submits the current print-ready PDF without opening a
dialog; inspect `ui.printSettings` until `busy` becomes false and check `status`/`detail`. The
browser keeps its own print hook. PDF export remains
separate. GridCraft accepts the existing `file.print` sheet/pagination params on
`ui.printSubmit`, and the page range of `ui.printSettings` when the call names neither `from` nor
`to`; the engine `file.print` command returns the PDF without spooling.

`file.print`, `file.exportPdf` and `file.printPreview` take the same `from` and `to`. Only those
pages print, and their headers and footers keep the whole job's `&P` and `&N`. A range that
starts after the last page is an error, `to` past the last page stops there, and `from` greater
than `to` prints the pages between them. `file.printPreview` then lists only the pages that
print, each under its number in the job, with the job's page count as `total`.
