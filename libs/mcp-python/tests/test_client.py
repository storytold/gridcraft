"""Protocol and API tests for the GridCraft control-channel client."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from gridcraft_mcp import CommandError, ConnectionError, GridCraftClient

DEFAULT_TOKEN = "a" * 64


def _make_client(server, **kwargs) -> GridCraftClient:
    kwargs.setdefault("token", server.token)
    return GridCraftClient(port=server.port, timeout=5.0, **kwargs)


def _engine_calls(server):
    """Return (command, params) for each engine.execute request."""
    calls = []
    for request in server.requests:
        if request.get("method") == "engine.execute":
            params = request.get("params", {})
            calls.append((params.get("command"), params.get("params", {})))
    return calls


def test_auth_is_first_line_and_no_jsonrpc(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        client.list_commands()

    assert server.requests[0] == {
        "id": 0,
        "method": "auth",
        "params": {"token": server.token},
    }
    assert all("jsonrpc" not in request for request in server.requests)
    assert server.requests[1]["method"] == "engine.commands"


def test_auth_failure_raises_connection_error(server_factory):
    server = server_factory(token="b" * 64)
    client = _make_client(server, token="c" * 64)
    with pytest.raises(ConnectionError, match="refused the control token"):
        client.start()
    assert client._socket is None


def test_token_from_environment(server_factory, monkeypatch):
    server = server_factory()
    monkeypatch.setenv("GRIDCRAFT_CONTROL_TOKEN", server.token)
    with GridCraftClient(port=server.port, timeout=5.0) as client:
        assert client.list_commands() == [
            {"id": "cell.set", "label": "Set Cell"}
        ]


def test_token_from_file(server_factory, tmp_path, monkeypatch):
    server = server_factory()
    token_file = tmp_path / "agent-control.token"
    token_file.write_text(server.token + "\n", encoding="utf-8")
    monkeypatch.delenv("GRIDCRAFT_CONTROL_TOKEN", raising=False)
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "empty"))
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path / "runtime"))

    with GridCraftClient(
        port=server.port, token_file=token_file, timeout=5.0
    ) as client:
        client.list_commands()

    assert server.requests[0]["params"]["token"] == server.token


def test_missing_token_raises_connection_error(tmp_path, monkeypatch):
    monkeypatch.delenv("GRIDCRAFT_CONTROL_TOKEN", raising=False)
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path / "runtime"))
    client = GridCraftClient(
        port=1, token_file=tmp_path / "missing.token", timeout=1.0
    )
    with pytest.raises(ConnectionError, match="No GridCraft control token"):
        client.start()


def test_request_and_reply_match_protocol_doc(server_factory):
    doc = (
        Path(__file__).resolve().parents[3]
        / "docs"
        / "control-protocol.md"
    ).read_text(encoding="utf-8")
    lines = doc.splitlines()
    example_request = next(
        json.loads(line)
        for line in lines
        if line.startswith('{"id": 1, "method": "engine.execute"')
    )
    example_reply = next(
        json.loads(line)
        for line in lines
        if line.startswith('{"id": 1, "ok": true')
    )
    assert "sheet.read" in doc and "cell.get" in doc

    def handler(request):
        if request.get("method") == "engine.execute":
            return True, example_reply["result"]
        return False, "unexpected method"

    server = server_factory(handler=handler)
    with _make_client(server) as client:
        result = client.execute_command(
            example_request["params"]["command"],
            **example_request["params"]["params"],
        )

    assert server.requests[1] == example_request
    assert result == example_reply["result"]


def test_read_range_uses_sheet_read_documented_shape(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        values = client.read_range("A1:B2", sheet="Sheet1")

    assert server.requests[1] == {
        "id": 1,
        "method": "sheet.read",
        "params": {"range": "A1:B2", "sheet": "Sheet1"},
    }
    assert values == [["Product", "Sales"], ["Widget", 100]]


def test_command_error_on_error_reply(server_factory):
    def handler(request):
        return False, "no sheet named `Missing`"

    server = server_factory(handler=handler)
    with _make_client(server) as client:
        with pytest.raises(CommandError) as excinfo:
            client.read_range("A1", sheet="Missing")

    assert excinfo.value.command == "sheet.read"
    assert excinfo.value.response["ok"] is False
    assert "Missing" in str(excinfo.value)


def test_public_methods_send_expected_commands(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        assert client.new_workbook() is True
        client.open_workbook("book.xlsx")
        client.save_workbook("out.xlsx")
        client.export_csv("out.csv")
        assert client.set_cell("A1", "=1+1") is True
        cell = client.get_cell("A1")
        assert cell["cell"] == "A1"
        client.write_range("A1:A3", [[10], [20], [30]])
        assert client.read_range("A1:B2") == [["Product", "Sales"], ["Widget", 100]]
        assert client.evaluate_formula("=SUM(A1:A3)") == 60
        client.format_range(
            "B2:B4",
            bold=True,
            italic=False,
            font_name="Calibri",
            font_size=12,
            font_color="#C00000",
            fill_color="#DDEBF7",
            number_format="Currency",
            horizontal_align="center",
            wrap_text=True,
            borders="bottom",
        )
        client.format_range("C1:C2", number_format="0.00")
        client.add_conditional_format(
            "D1:D10", {"type": "top10", "rank": 10}
        )
        table = client.create_table(
            range="A1:B3", name="SalesData", header=True
        )
        assert table["table"] == "SalesData"
        chart = client.insert_chart(
            range="A1:B3", chart_type="column", title="Sales"
        )
        assert chart["chart"] == 1
        sorted_info = client.sort_range(
            "A1:B4", sort_by=[{"column": 1, "order": "descending"}]
        )
        assert sorted_info["sorted"] == "A1:B4"
        assert client.inspect_workbook()["title"] == "Book1"

    calls = _engine_calls(server)
    commands = [command for command, _ in calls]
    assert commands == [
        "file.new",
        "file.exportCsv",
        "cell.set",
        "range.setValues",
        "formulas.evaluate",
        "home.bold",
        "home.italic",
        "home.fontName",
        "home.fontSize",
        "home.fontColor",
        "home.fillColor",
        "home.numberFormat",
        "home.alignCenter",
        "home.wrapText",
        "home.borders",
        "home.numberFormat",
        "home.conditionalFormat",
        "insert.table",
        "insert.chart",
        "data.sort",
    ]
    calls_by_command = {command: params for command, params in calls}
    assert calls_by_command["file.new"] == {}
    assert calls_by_command["range.setValues"] == {
        "range": "A1:A3",
        "values": [[10], [20], [30]],
        "parse": True,
    }
    assert calls_by_command["formulas.evaluate"] == {
        "formula": "=SUM(A1:A3)"
    }
    assert calls_by_command["home.numberFormat"] == {
        "range": "C1:C2",
        "code": "0.00",
    }
    assert calls_by_command["data.sort"] == {
        "range": "A1:B4",
        "keys": [{"column": "B", "order": "desc"}],
    }

    methods = [request["method"] for request in server.requests]
    assert "app.open" in methods and "app.save" in methods
    assert "cell.get" in methods and "sheet.read" in methods
    assert "document.inspect" in methods
    # File exports and cell writes still go through engine.execute.
    assert ("file.exportCsv", {"path": "out.csv"}) in calls
    assert ("cell.set", {"cell": "A1", "input": "=1+1"}) in calls


def test_stop_closes_connection(server_factory):
    server = server_factory()
    client = _make_client(server)
    client.start()
    client.stop()
    with pytest.raises(ConnectionError, match="Not connected"):
        client.list_commands()
