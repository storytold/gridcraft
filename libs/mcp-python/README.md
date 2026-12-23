# GridCraft Python Client

A Python client for the [GridCraft](https://github.com/storytold/gridcraft) control channel.
It drives a running GridCraft window over the newline-delimited JSON control protocol, so
scripts, notebooks and agents can create workbooks, write and read ranges, evaluate formulas,
format cells, create tables and charts, and save files.

## Installation

From the repository root:

```sh
pip install -e libs/mcp-python
```

For development extras (pytest):

```sh
pip install -e "libs/mcp-python[dev]"
```

## Quick start

Start GridCraft with a control port in one terminal:

```sh
gridcraft --control 7979
```

The control server requires the app token. The client reads `GRIDCRAFT_CONTROL_TOKEN` when set,
otherwise `agent-control.token` in the GridCraft settings folder
(`~/.config/gridcraft` on Linux, `~/Library/Application Support/GridCraft` on macOS,
`%APPDATA%\GridCraft` on Windows). You can also pass `token=` or `token_file=` explicitly.

Then use the client:

```python
from gridcraft_mcp import GridCraftClient

with GridCraftClient(port=7979) as client:
    client.new_workbook()
    client.set_cell("A1", "Product")
    client.set_cell("B1", 100)
    print(client.read_range("A1:B1"))
```

## Documentation

- [Usage examples](docs/usage_examples.md) — the full API with examples
- [Control protocol](../../docs/control-protocol.md) — request, reply and authentication details
- [MCP tools](../../docs/mcp.md) — the equivalent tools exposed by `gridcraft-cli mcp`

## Examples

Runnable scripts live in [`examples/`](examples) and require a GridCraft instance with a control
port on `7979`:

```sh
python3 examples/basic_usage.py
python3 examples/data_analysis.py
python3 examples/charts_and_tables.py
python3 examples/automation.py
```

## Tests

```sh
pytest
```

Unit and protocol tests use a real TCP control port implemented in the test suite. The
integration test starts `gridcraft --control` when the binary is available (`GRIDCRAFT_BIN` or
`gridcraft` on `PATH`) and is skipped otherwise.

## Licence

Dual-licensed under MIT or Apache-2.0, like the rest of GridCraft.
