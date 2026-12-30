# Queries evaluated by another program

`data.fromExternalQuery` writes the rows of an M query on a sheet. GridCraft doesn't evaluate the
query: it starts a program you installed, gives it the query and reads the rows back. Nothing of that
program is linked into GridCraft or shipped with it.

The program is [BIcraft](https://github.com/digorpeptra/BIcraft)'s command-line tool
(`bicraft-cli`, MIT OR Apache-2.0, Windows, Linux and macOS), or any other that answers the same way.

## Set it up

Put the full path of the program in the `GRIDCRAFT_QUERY_PROGRAM` environment variable and start
GridCraft. Without the variable the command does nothing and says so.

```sh
GRIDCRAFT_QUERY_PROGRAM=/opt/bicraft/bicraft-cli gridcraft book.xlsx
```

## Run a query

| Parameter | Meaning |
|---|---|
| `query` | the M text |
| `folder` | the only folder whose files the query may read; without it, none (the program's message then calls it `data_root`) |
| `limit` | the first rows only, 1 to 10,000 |
| `at` | the cell to write from; without it, a new sheet with a table |
| `sheet` | the new sheet's name |

```json
{"query": "let S = Csv.Document(File.Contents(\"/data/sales.csv\")) in Table.PromoteHeaders(S)",
 "folder": "/data"}
```

The import is one undo step. Text stays text: `001` keeps its zeros and a value that starts
with `=` isn't a formula. Dates become dates of the workbook's date system; one before 1900 stays text.
An error value comes as a blank cell, and the answer's `errors` counts them by column.

## Limits

- 10,000 rows. A longer result is refused, not cut, unless `limit` asked for its first rows.
- The query isn't kept in the workbook and can't be refreshed.
- No network source: GridCraft never asks the program for one.
- The program is stopped after 70 seconds. The window waits meanwhile.
- Not on the web.

## What keeps it safe

Only the environment variable chooses the program: no parameter, workbook or macro does, and
neither a macro nor a script can run the command. Under `--automation-read-root`, `folder` must be
inside that root. The program applies `folder` itself and runs with your user account; GridCraft's
[sandbox](sandbox.md) doesn't confine it, since you chose it.

Two things follow from the program opening the files itself. It is given the folder that links lead
to, already checked, but someone who can replace that folder while the query runs can still send it
elsewhere. And when it is late only the program is stopped: a script put in its place that leaves
another process running has to end it itself.

## What the program receives

It is started as `PROGRAM run --file -` and reads one JSON array on its standard input:
`[{"command": "query.preview", "params": {"expression", "limit", "scalar", "explain", "timeout_ms", "data_root"?}}]`.
It answers on its standard output with
`{"results": [{"columns": [{"name", "date_kind"?}], "rows": [[…]], "truncated", "errors": [{"column", "count", "context"?: {"message"}}]}]}`,
or `{"error": "…"}`. `date_kind` is `date`, `datetime`, `datetimezone`, `time` or `duration`; dates and
times are ISO 8601 text, durations a number of days. A sheet has no time zones: a `datetimezone` keeps
the date and time written and loses its zone. Text that isn't a date or time stays text.
