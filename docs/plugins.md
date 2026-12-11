# Plugins: worksheet functions from a helper process

> **Last reviewed:** 2026-12-07 · **Last updated:** 2026-12-07 · **Change:** major (created) · **Target:** Microsoft Excel (Microsoft 365)

A plugin adds worksheet functions to GridCraft. It is a program that you declare in a manifest.
GridCraft starts it and asks which functions it serves; from then on a formula such as
`=DEMO_DF(B1, 2)` is one line of JSON to the plugin and one line back.

The plugin is a separate process, so it can be written in any language, link any library and
keep state between calls. A fault in it can't take the spreadsheet down. Excel's equivalent, an
XLL, is loaded into Excel's own process; GridCraft loads no foreign code.

## The manifest

A manifest is a JSON file:

```json
{"command": "bin/my-plugin", "args": [], "timeout_ms": 30000}
```

- `command`: the program. A bare name is looked up on `PATH`; a path with a folder is relative
  to the manifest.
- `args` (optional): its arguments.
- `timeout_ms` (optional): the time limit of one call, 30 seconds by default.

The desktop app loads every `*.json` file in the `plugins` folder of its settings folder
(`~/.config/gridcraft/plugins` on Linux), unless `GRIDCRAFT_NO_PREFS` is set. `gridcraft-cli`
loads the ones named with `--plugin FILE.json`. The web app has no processes, so no plugins.

**A plugin runs with your permissions and is not sandboxed: install only programs you trust.**
Only a manifest can name a program, and only you can place one. A workbook can't: the plugin
host can't read workbooks (`cargo xtask layers` forbids it), so opening a file never runs
code. A workbook that calls a plugin you don't have shows `#NAME?`.

## The protocol

UTF-8, one JSON value per line, a request and then its answer. GridCraft writes to the plugin's
standard input and reads its standard output; standard error is the plugin's own.

```
→ {"describe":1}
← {"protocol":1,"functions":[
    {"name":"DEMO_CURVE","summary":"Builds a flat discount curve and returns its handle.",
     "volatile":true,"args":[{"name":"name"},{"name":"rate"}]},
    {"name":"DEMO_DF","args":[{"name":"curve"},{"name":"years","optional":true}]}]}

→ {"call":"DEMO_DF","args":["mxn#1988abe9",2]}
← 0.8693582353988059
```

- **`describe`** carries the protocol GridCraft speaks, and the answer the one the plugin
  speaks: anything but `1` and it isn't loaded. A function's name is letters, digits, `_` and
  `.`, and starts with a letter. A name that a built-in function or another plugin has is not
  registered, and the log says so. Optional arguments are the last ones.
- **`call`** is answered with a value: `null` (an empty cell), a number, a string, `true` or
  `false`, an error such as `{"e":"#N/A"}`, or a range, which is a list of rows of equal length
  and spills. An argument that is a range arrives the same way, whole.
- The plugin exits when its standard input ends.

The reference plugin, `crates/plugin/src/demo.rs`, is all of this in fifty lines.

## Objects and handles

A plugin's state lives in its process, so one cell can build an object and others use it:

```
B1: =DEMO_CURVE("mxn", A1)     →  mxn#1988abe9
C1: =DEMO_DF(B1, 2)            →  0.8693582353988059
```

`DEMO_CURVE` keeps the curve in the plugin and returns a handle, which is plain text. `DEMO_DF`
takes the cell that holds it, so `C1` is calculated after `B1`. Two rules make this safe:

1. The handle contains a hash of the constructor's inputs. New inputs give a new text, so the
   cells that take the handle are calculated again; a handle that no longer matches its object
   is answered with `#N/A`, never with another object's numbers.
2. A constructor is declared `"volatile": true`: like `RAND`, it is evaluated on every
   recalculation, so the object exists again after the workbook is reopened or the plugin
   restarted. It should build nothing when its inputs haven't changed.

## When a plugin fails

A call that gets no answer within the time limit, an answer that isn't JSON, or a plugin that has
stopped, is `#N/A`; the process is killed and a warning is logged. For the next 5 seconds its
functions are `#N/A` at once, so a recalculation of thousands of cells waits for one time limit
and not for thousands. The first call after that starts the program again. An answer that isn't
a value (a ragged range, an unknown error) is `#VALUE!`.

Calls are made one at a time: a slow one blocks the recalculation until it answers or times out.
