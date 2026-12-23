# Usage Examples

The client talks to a running GridCraft window started with `gridcraft --control PORT`. Every
connection authenticates with the app token before any other request is sent. See the
[README](../README.md#quick-start) for where the token comes from.

## Connecting

```python
from gridcraft_mcp import GridCraftClient

with GridCraftClient(port=7979) as client:
    print(client.inspect_workbook())
```

The client authenticates with the `auth.challenge` handshake and verifies the server proof
before sending its own proof; the token never crosses the wire. Use an explicit token or token
file when GridCraft runs with a custom token:

```python
with GridCraftClient(port=7979, token="...") as client:
    ...
```

After `new_workbook()` or `open_workbook()` the client binds to the stable `window` and `doc`
ids returned by `file.new`/`app.open` and passes the `window` selector on later calls (falling
back to `doc` only when a client was configured with `doc=` alone). Switching the active window
or workbook in GridCraft therefore does not redirect writes or saves. Pass `window=` or `doc=`
to `GridCraftClient` to pin an explicit target for the whole session; pinned targets are
revalidated with `window.list()` when the connection starts. If create/open returns no stable
identity, or a reconnect makes the automatic binding stale, the client blocks targeted calls
until `new_workbook()` or `open_workbook()` binds again.

## Workbooks and files

```python
with GridCraftClient(port=7979) as client:
    client.new_workbook()              # file.new
    client.new_workbook(sample="sales")  # file.new {sample: "sales"}
    client.open_workbook("book.xlsx")  # app.open
    client.save_workbook("book.xlsx")  # file.save with an explicit path
    client.save_workbook()             # file.save to the existing path
    client.export_csv("data.csv")      # file.exportCsv for the active sheet
```

`save_workbook()` without a path raises `ValueError` for an untitled workbook instead of
opening GridCraft's interactive Save As dialog. `list_windows()` returns the open windows and
`inspect_workbook()` returns the workbook summary.

## Cells and ranges

```python
with GridCraftClient(port=7979) as client:
    client.new_workbook()
    client.set_cell("A1", "Product")
    client.set_cell("B1", "Sales")
    client.set_cell("A2", "Widget")
    client.set_cell("B2", 100)

    cell = client.get_cell("B2")       # cell.get: value, formula, text, style, ...
    rows = client.read_range("A1:B2")  # sheet.read

    client.write_range(
        "A3:B4",
        [["Gadget", 150], ["Gizmo", 200]],
    )
```

`read_range` uses the documented `sheet.read` method and returns its `values` rows. Pass
`formulas=True` or `formatted=True` for those read modes. `write_range` uses
`range.setValues`; strings starting with `=` are entered as formulas.

## Formulas

```python
with GridCraftClient(port=7979) as client:
    client.write_range("A1:A3", [[10], [20], [30]])
    total = client.evaluate_formula("=SUM(A1:A3)")  # formulas.evaluate
    assert total == 60
```

`evaluate_formula` evaluates without changing the sheet. It raises `CommandError` when the
formula cannot be entered in a cell.

## Formatting

```python
with GridCraftClient(port=7979) as client:
    client.format_range(
        "B2:B10",
        number_format="Currency",
        bold=True,
        fill_color="#DDEBF7",
    )
    client.format_range(
        "A1:A10",
        horizontal_align="center",
        wrap_text=True,
        font_size=12,
    )
    client.add_conditional_format(
        "B2:B10",
        {"type": "top10", "rank": 10, "preset": "lightRedFill"},
    )
```

`format_range` composes the engine's `home.*` commands (`home.bold`, `home.italic`,
`home.fontName`, `home.fontSize`, `home.fontColor`, `home.fillColor`, `home.numberFormat`,
`home.alignLeft`/`alignCenter`/`alignRight`/`justify`, `home.wrapText`, `home.borders`).
Supported options are `bold`, `italic`, `underline`, `font_name`, `font_size`, `font_color`,
`fill_color`, `number_format` (a named format such as `"Currency"` or a format code such as
`"0.00"`), `horizontal_align`, `wrap_text` and `borders`. `add_conditional_format` uses
`home.conditionalFormat` with the rule shape documented by `gridcraft-cli commands`.

## Tables

```python
with GridCraftClient(port=7979) as client:
    info = client.create_table(
        range="A1:E101",
        name="SalesData",
        style="TableStyleMedium2",
        header=True,
    )
    print(info["table"], info["range"])
```

`create_table` uses `insert.table` and returns `{"table": name, "range": ...}`.

## Charts

```python
with GridCraftClient(port=7979) as client:
    chart = client.insert_chart(
        range="A1:C4",
        chart_type="column",
        title="Sales and Profit by Product",
        at="F2",
    )
    print(chart["chart"])
```

`insert_chart` uses `insert.chart` with `range`, `chart_type`, `title`, `subtype`, `at`,
`width` and `height`. Supported types are the ones documented by the engine: `column`, `bar`,
`line`, `pie`, `doughnut`, `area`, `scatter`, `bubble`, `radar`, `combo`, `histogram`,
`waterfall`, `funnel`, `treemap`, `sunburst`, `boxWhisker` and `stock`.

## Sorting

```python
with GridCraftClient(port=7979) as client:
    client.sort_range(
        range="A2:E101",
        keys=["D desc", "B"],
        header=False,
        sheet="Sheet1",
    )
```

`sort_range` uses `data.sort`. Keys may be strings like `"B"` or `"B desc"`, or mappings such
as `{"column": "D", "order": "desc"}`. A numeric `column` is treated as a zero-based column
index.

## Raw engine commands

Any engine command can be run through `execute_command`:

```python
with GridCraftClient(port=7979) as client:
    client.execute_command("formulas.calculateNow")
    client.execute_command("cell.set", cell="A1", input="=1+1")
```

`list_commands()` returns the engine command catalogue via `engine.commands`.
`inspect_workbook()` returns the workbook summary via `document.inspect`.

## Tests

Run the suite from `libs/mcp-python`:

```sh
pytest
```

Protocol tests use a real TCP control port. The integration test starts `gridcraft --control`
when `GRIDCRAFT_BIN` or `gridcraft` is available and is skipped otherwise.
