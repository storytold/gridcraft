# GridCraft MCP server

`gridcraft-cli mcp` exposes GridCraft to AI agents over the [Model Context Protocol](https://modelcontextprotocol.io):
newline-delimited JSON-RPC 2.0 on stdin/stdout (protocol `2025-06-18`; `2025-03-26` and `2024-11-05` clients are
answered in their own version). Logs go to stderr.

Where tool calls go:

| Mode | Command | What it drives |
|---|---|---|
| Live (default) | `gridcraft-cli mcp` | The open GridCraft window while AI agents may use it (below), otherwise a session without a window. |
| Headless | `gridcraft-cli mcp --headless --automation-read-root /path/to/project --automation-write-root /path/to/project/out` | An in-process engine session without a window. `--in`, `--sample`, and `--region` also select this mode. |
| Remote (deprecated) | `gridcraft-cli mcp --connect 7979` | A running app started with `gridcraft --control 7979`, reached with the same challenge handshake (see [`control-protocol.md`](control-protocol.md)). Prints a deprecation line on stderr; it will be removed in a later release. |

## Agents in the open window

One switch serves every Craft app: **ArtCraft Launcher › Settings › AI agents › Let AI agents use
Craft apps** (with the suite's `AI-MCP` flag on). The launcher adds one `ArtCraft` entry to the MCP
clients it knows; GridCraft itself writes no client configuration.

While the switch names GridCraft, the open window serves its control channel on loopback and
publishes `agent-connection.json` in its settings folder (`%APPDATA%\GridCraft`,
`~/Library/Application Support/GridCraft`, `~/.config/gridcraft`): the port, the process id and the
token file (`agent-control.token`, readable by its owner only). Plain `gridcraft-cli mcp` reads that file
before every tool call, so the client's configuration holds no port and no token, and the app may
start, quit or move to another port while the client stays connected. The client authenticates the
window first (`auth.challenge`): the window proves it holds the token before the client sends its
own proof, and the token never crosses the wire. When the switch turns off, the window stops
listening and removes the file at once, without a restart; a file a crashed run left is removed
at the next start.

**File › Options › Agents** shows where the link stands, the control port (0 picks a free one),
the folders agents may open from and save to, and what `gridcraft-cli mcp` does while GridCraft is
closed: start it and wait (the default), use a session without a window with the agent folders, or
report that GridCraft isn't running. `--when-closed launch|headless|error` overrides that choice for
one MCP session. A session that went headless stays headless, so workbooks don't move under the
agent. The settings are kept in `agents.json` in the settings folder; agents can't change them
(`options.agents` refuses an agent request).

Agent requests are confined to the agent folders, in the window as in a headless session: the
folders set on the Agents page, or `Documents/ArtCraft/Agents/GridCraft` (created when used) for an
empty one. Opening or saving outside them, and a screenshot outside the write folder, is refused
with the reason. Input an agent sends (`ui.key`, `ui.click`, `ui.text`, …) is applied in later
frames; until it has all been applied, those frames run with the agent folders too, so a Ctrl+S or
an edit on the Agents page sent by an agent can't save outside them or widen them. What the person
does in the window is otherwise not confined. With agents let in but no usable folder (the default
agent folder can't be made), nothing may be opened or saved. The `agent_folders` tool tells the
agent which folders those are, as the window really opened them. With the switch off, `gridcraft-cli mcp` serves a session
without a window with only the folders given to the command (see below), as it always did.

`--control PORT` runs the same server for the whole run (scripts, tests), confined the same way (to
the agent folders, or to `--automation-read-root` / `--automation-write-root` on the desktop app);
the Agents page then says the launch options manage the connection.

## MCP clients

With the ArtCraft Launcher, turn on its AI agents switch: it registers the suite once. Without it,
add `gridcraft-cli mcp` as a stdio server in the client's MCP settings:

```json
{
  "mcpServers": {
    "gridcraft": {
      "command": "gridcraft-cli",
      "args": ["mcp"]
    }
  }
}
```

To start a headless session with a workbook open, use the following configuration. Both folders
must already exist, and the workbook must be inside the read folder.

```json
{
  "mcpServers": {
    "gridcraft": {
      "command": "gridcraft-cli",
      "args": [
        "mcp", "--headless",
        "--automation-read-root", "/path/to/project",
        "--automation-write-root", "/path/to/project/out",
        "--in", "/path/to/project/book.xlsx"
      ]
    }
  }
}
```

## Tools

| Tool | Arguments | Does |
|---|---|---|
| `execute_command` | `command`, `params?` | Runs **any** engine command (`cell.set`, `home.bold`, `data.removeDuplicates`, …). |
| `list_commands` | `search?` | Command ids, labels, ribbon paths, shortcuts and parameter docs. |
| `list_windows` | — | Open windows: window id, workbook (`doc`) id, title ("Book1", or "Book1:2" for a workbook's second window), unsaved changes, active, hidden. |
| `inspect_workbook` | — | Sheets, used ranges, tables, charts, names, selection, history. |
| `read_range` | `range?`, `sheet?`, `formulas?`, `formatted?` | Rows of values (default: the used range). |
| `write_range` | `range`, `values` (2-D), `parse?` | `range.setValues`; strings starting with `=` are formulas, other strings are read like typed input unless `parse: false` stores them as text. `converted` in the result lists the strings read as a number, date, time, boolean or error. |
| `set_cell` / `get_cell` | `cell`, `input` / `cell` | Enter one cell / read value, formula, display text, style. |
| `evaluate_formula` | `formula`, `cell?` | Evaluates without changing the sheet. A formula that couldn't be entered in a cell (it doesn't parse, or a function gets the wrong number of arguments) is an error saying why. |
| `select` | `range`, `active?` | Sets the selection. |
| `format_range` | `range`, `bold?`, `italic?`, `underline?`, `fontName?`, `fontSize?`, `fontColor?`, `fillColor?`, `numberFormat?`, `horizontalAlign?`, `wrapText?`, `borders?` | Composes the `home.*` formatting commands. |
| `insert_chart` | `range`, `type`, `title?`, `subtype?`, `at?` | `insert.chart`. |
| `create_table` | `range`, `style?`, `header?`, `name?` | `insert.table`. |
| `sort_range` | `keys`, `range?`, `header?` | `data.sort`; keys are `"B"`, `"B desc"` or `{column, order}`. |
| `filter` | `column`, `range?`, `values?`, `custom?`, `top?`, `blanks?`, `clear?` | `data.filterBy` (turns AutoFilter on when needed). |
| `open_workbook` / `save_workbook` / `new_workbook` | `path` / `path?` / `sample?` | Files (`.xlsx`, `.csv`, `.tsv`, `.json`, `.html`). |
| `undo` / `redo` | `steps?` | History. |
| `screenshot` | `path` | PNG of the window (the open window only; inside the write folder for agents). |
| `list_functions` | `search?`, `category?` | Worksheet functions with signatures. |
| `agent_folders` | | `read_folder` and `write_folder`: where this session's file commands may open and save (`null`: none). |

Every tool that acts on a workbook (all but `list_commands`, `list_functions`, `list_windows`, `open_workbook`,
`new_workbook`, `screenshot` and `agent_folders`) also takes `window` or `doc`, an id from `list_windows`, and acts in that window
(for `doc`, the workbook's most recent window) without bringing it forward. Without them it acts in the active window.

Results are one text block holding pretty JSON; failures set `isError: true` with a readable message. Unknown tools,
missing required arguments and wrong argument types are JSON-RPC `-32602` errors; malformed JSON is `-32700`; unknown
methods `-32601`.

## Resources

- `gridcraft://workbook` — `document.inspect` of the active workbook.
- `gridcraft://commands` — every command with its parameter docs.
- `gridcraft://functions` — every worksheet function.

`prompts/list` returns an empty list.

## Example session

```text
→ {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}
→ {"jsonrpc":"2.0","method":"notifications/initialized"}
→ {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"write_range","arguments":{"range":"A1","values":[["Item","Cost"],["Rent",1200],["Food",400],["Total","=SUM(B2:B3)"]]}}}
→ {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_range","arguments":{"range":"B4"}}}
← {"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"{\n  \"range\": \"B4\", ... \"values\": [[1600.0]]\n}"}],"isError":false}}
```

## Embedding

`gridcraft-mcp` is a library: `Server::new(Box::new(Headless::new()))` or
`Server::new(Box::new(gridcraft_mcp::agents::control_window("7979")?))`, then `Server::serve(stdin, stdout)` or
`Server::handle_line(line) -> Option<String>`. Implement the `Backend` trait (`call(method, params)`) to drive another
host.

## Data from the web

`data.fromWeb`, `data.refreshConnection` and `data.refreshAll` queue a fetch and answer at once;
`data.webConnections` says when a connection's data arrived or why its refresh failed. A command
that is refused at once, such as an import with an unknown `format`, returns its error. An import
that fails after its fetch was queued adds no connection, and only the window says why. Only the
desktop app fetches; a session without a window answers that it can't. An agent can refresh from the sites the person has
allowed for the open workbook, and can't allow one itself: the person does that by importing from
the site or allowing it in the window. An address an agent puts into the From Web dialog
(`ui.dialog`, `ui.dialog.set`, or typed input) is looked up when the person clicks OK with the
pointer, each time. Enter looks an address up once the person has emptied the field or put their
own in place of all of it, typed or pasted; adding to the address or shortening it leaves it the
agent's. A click on OK or on the Navigator's Load counts for the address and table that were shown
when the press began. A table or address an agent puts into the Navigator is loaded when the person
clicks Load with the pointer; a key loads nothing there, and the person can go back and enter the
address themselves.

## Restrict file access to a folder

Use the in-process server with read and write folders chosen by the operator. For
example, keep inputs readable and allow outputs only in a nested directory:

```sh
gridcraft-cli mcp --headless --automation-read-root /path/to/project --automation-write-root /path/to/project/_artcraft
```

These folders apply to sessions without a window. Without `--headless`, while agents may use an
open GridCraft window, calls go to that window, which uses the folders of its Agents page instead.

Both folders must already exist. Give the same folder to both options if read and
write access should have the same boundary; sibling folders also work. The CLI
uses the separate root flags from DeckCraft and VectorCraft, without a `--root`
alias. Relative paths keep their working-directory-based meaning.

If you have a headless MCP registration that omitted either root, add both flags before
restarting it. Explicit headless invocations exit with status 2 when a required root is missing.
Plain `mcp` can still use the launcher settings and accepts either root as an optional override.
When no settings directory is available, plain `mcp` requires both roots to start its headless
fallback. The startup message and MCP initialization say which policy is active.
Relative paths are relative to the server's working directory, and still have to
resolve inside the corresponding root. Roots must exist and be directories.
Duplicate root flags and empty roots are errors. Both `--automation-read-root DIR`
and `--automation-read-root=DIR` are accepted (likewise for the write root).

The checks apply before `--in FILE` is opened and at the engine's file I/O
boundary: workbook open/save, CSV and text import, picture import, CSV/HTML/PDF
export, `file.print` with a path, implicit Save to the workbook's current path,
and the temporary path used for atomic saving. `execute_command` and nested
commands use the same checks. Returning workbook/PDF bytes without writing a path
still works in read-only mode. Resolving symlinks and comparing whole path
components rejects traversal outside the root and similarly named sibling
folders. Canonical components are compared exactly; Unicode case folding never
widens a root. Dangling links are refused.

Root flags cannot be combined with `--connect`: a `--control` app applies its own folders
(given to the desktop app), so the CLI refuses that configuration rather than advertising a
restriction it cannot apply. This is a file policy for the
headless MCP server, not an OS sandbox. Native roots capture open directory handles
from the operator-selected paths before resolving their canonical names. A root
name swapped during initialization cannot replace the captured directory authority.
After resolving and checking a path, reads open it relative to the retained read
root. Saves pin the authorized parent directory, then create a fresh temporary
file exclusively and rename it through that same handle. Replacing a checked
path component with a symlink cannot redirect these operations outside the root.
A pre-existing `.sctmp` file or symlink is left untouched and does not block a save.
The parent directory is an authorized object: a later rename of that directory
does not revoke its open handle. Hard links, other local programs' own access,
and a process-wide OS sandbox remain outside this document-I/O policy.

The canonical path policy follows the implementation accepted in
[DeckCraft #247](https://github.com/storytold/deckcraft/pull/247); the additional
native handle-based I/O uses `cap-std`, with native-only `getrandom` temporary names.
On macOS and Linux the component-containment rule is equivalent. On Windows GridCraft
compares canonical components exactly rather than applying Unicode lowercasing,
so distinct directories on case-sensitive volumes cannot be conflated. A casing
mismatch can conservatively refuse access. Windows path display also preserves
non-Unicode paths and strips only recognised verbatim disk/UNC prefixes. Native
Windows validation is still needed.

Example MCP client configuration:

```json
{
  "mcpServers": {
    "gridcraft": {
      "command": "/path/to/gridcraft-cli",
      "args": ["mcp", "--headless", "--automation-read-root", "/path/to/project", "--automation-write-root", "/path/to/project/_artcraft"]
    }
  }
}
```

This implementation adapts Isaac Levine's [PR #480](https://github.com/storytold/gridcraft/pull/480) and additionally checks the
initial `--in` file and the atomic-save temporary path, and covers the current
command layout. Related issues: #445 and #2172.
