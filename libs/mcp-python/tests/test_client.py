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


def _is_hex256(value):
    return (
        isinstance(value, str)
        and len(value) == 64
        and all(char in "0123456789abcdefABCDEF" for char in value)
    )


def test_auth_challenge_handshake_first_and_no_token(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        client.list_commands()

    assert server.requests[0]["method"] == "auth.challenge"
    assert _is_hex256(server.requests[0]["params"]["clientNonce"])
    assert server.requests[1]["method"] == "auth"
    proof = server.requests[1]["params"]["proof"]
    assert _is_hex256(proof)
    assert "token" not in server.requests[1]["params"]
    assert server.token not in json.dumps(server.requests)
    assert server.requests[2]["method"] == "engine.commands"
    assert all("jsonrpc" not in request for request in server.requests)


def test_auth_rejects_bad_server_proof_before_client_proof(server_factory):
    server = server_factory(bad_server_proof=True)
    client = _make_client(server)
    with pytest.raises(ConnectionError, match="could not prove"):
        client.start()
    assert len(server.requests) == 1
    assert server.requests[0]["method"] == "auth.challenge"
    assert client._socket is None


def test_auth_wrong_token_fails_before_sending_proof(server_factory):
    server = server_factory(token="b" * 64)
    client = _make_client(server, token="c" * 64)
    with pytest.raises(ConnectionError, match="could not prove"):
        client.start()
    assert len(server.requests) == 1
    assert client._socket is None


def test_token_from_environment(server_factory, monkeypatch):
    server = server_factory()
    monkeypatch.setenv("GRIDCRAFT_CONTROL_TOKEN", server.token)
    with GridCraftClient(port=server.port, timeout=5.0) as client:
        assert client.list_commands() == [
            {"id": "cell.set", "label": "Set Cell"}
        ]
    assert server.requests[0]["method"] == "auth.challenge"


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

    assert server.requests[0]["method"] == "auth.challenge"
    assert server.requests[1]["method"] == "auth"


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
    assert "auth.challenge" in doc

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

    assert server.requests[2] == example_request
    assert result == example_reply["result"]


def test_read_range_uses_sheet_read_documented_shape(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        values = client.read_range("A1:B2", sheet="Sheet1")

    assert server.requests[2] == {
        "id": 1,
        "method": "sheet.read",
        "params": {"range": "A1:B2", "sheet": "Sheet1"},
    }
    assert values == [["Product", "Sales"], ["Widget", 100]]


def test_command_error_keeps_connection_usable(server_factory):
    calls = {"count": 0}

    def handler(request):
        calls["count"] += 1
        if calls["count"] == 1:
            return False, "no sheet named `Missing`"
        return True, [{"id": "cell.set", "label": "Set Cell"}]

    server = server_factory(handler=handler)
    with _make_client(server) as client:
        with pytest.raises(CommandError) as excinfo:
            client.read_range("A1", sheet="Missing")
        assert client.list_commands() == [
            {"id": "cell.set", "label": "Set Cell"}
        ]

    assert excinfo.value.command == "sheet.read"
    assert excinfo.value.response["ok"] is False
    assert "Missing" in str(excinfo.value)


def test_transport_failure_clears_connection_and_allows_reconnect(server_factory):
    calls = {"count": 0}

    def handler(request):
        if request.get("method") == "engine.execute":
            params = request.get("params", {})
            if params.get("command") == "cell.set":
                calls["count"] += 1
                if calls["count"] == 1:
                    return "drop", None
                return True, {"cell": "A1", "value": "2"}
        return True, None

    server = server_factory(handler=handler)
    client = _make_client(server)
    client.start()
    try:
        with pytest.raises(ConnectionError):
            client.set_cell("A1", "1")
        assert client._socket is None
        client.start()
        assert client.set_cell("A1", "2") is True
    finally:
        client.stop()

    assert sum(
        request.get("method") == "auth.challenge"
        for request in server.requests
    ) == 2


def test_public_methods_send_expected_commands_and_target(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        assert client.new_workbook() is True
        assert client.doc == 1
        client.open_workbook("book.xlsx")
        assert client.window == 2 and client.doc == 2
        client.save_workbook("out.xlsx")
        client.export_csv("out.csv")
        assert client.set_cell("A1", "=1+1") is True
        cell = client.get_cell("A1")
        assert cell["cell"] == "A1"
        client.write_range("A1:A3", [[10], [20], [30]])
        assert client.read_range("A1:B2") == [
            ["Product", "Sales"],
            ["Widget", 100],
        ]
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
        assert client.list_windows()[0]["active"] is True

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

    # Calls after new_workbook target the stable window id from the reply.
    engine_requests = [
        request
        for request in server.requests
        if request.get("method") == "engine.execute"
    ]
    assert "window" not in engine_requests[0]["params"]
    assert engine_requests[1]["params"]["window"] == 2
    assert "doc" not in engine_requests[1]["params"]
    assert engine_requests[1]["params"]["command"] == "file.exportCsv"

    methods = [request["method"] for request in server.requests]
    assert "file.save" in methods and "app.open" in methods
    save_request = next(
        request
        for request in server.requests
        if request.get("method") == "file.save"
    )
    assert save_request["params"] == {"path": "out.xlsx", "window": 2}
    assert "cell.get" in methods and "sheet.read" in methods
    assert "document.inspect" in methods and "window.list" in methods
    assert ("file.exportCsv", {"path": "out.csv"}) in calls
    assert ("cell.set", {"cell": "A1", "input": "=1+1"}) in calls


def test_new_workbook_binds_stable_identity_from_reply(server_factory):
    def handler(request):
        method = request.get("method")
        if method == "engine.execute":
            command = request.get("params", {}).get("command")
            if command == "file.new":
                return True, {
                    "index": 7,
                    "title": "Report",
                    "doc": 200,
                    "window": 20,
                }
            if command == "cell.set":
                return True, {"cell": "A1", "value": "1"}
        return False, "unexpected"

    server = server_factory(handler=handler)
    with _make_client(server) as client:
        client.new_workbook()
        assert client.window == 20
        assert client.doc == 200
        client.set_cell("A1", 1)

    assert all(
        request.get("method") != "window.list"
        for request in server.requests
    )
    set_request = next(
        request
        for request in server.requests
        if request.get("method") == "engine.execute"
        and request["params"].get("command") == "cell.set"
    )
    assert set_request["params"]["window"] == 20


def test_new_workbook_without_stable_identity_blocks_until_rebind(server_factory):
    calls = {"new": 0}

    def handler(request):
        method = request.get("method")
        if method == "engine.execute":
            params = request.get("params", {})
            command = params.get("command")
            if command == "file.new":
                calls["new"] += 1
                if calls["new"] == 2:
                    return True, {"index": 0, "title": "Book1"}
                return True, {
                    "index": calls["new"] - 1,
                    "title": f"Book{calls['new']}",
                    "doc": calls["new"],
                    "window": calls["new"],
                }
            if command == "cell.set":
                return True, {"cell": "A1", "value": "1"}
        return False, "unexpected"

    server = server_factory(handler=handler)
    client = _make_client(server)
    client.start()
    try:
        assert client.new_workbook() is True
        assert client.window == 1 and client.doc == 1
        with pytest.raises(ConnectionError, match="stable window and doc"):
            client.new_workbook()
        assert client.window is None and client.doc is None
        with pytest.raises(ConnectionError, match="stable window and doc"):
            client.set_cell("A1", 1)
        assert client.new_workbook() is True
        assert client.window == 3 and client.doc == 3
        assert client.set_cell("A1", 1) is True
    finally:
        client.stop()


def test_window_target_is_preferred_over_doc(server_factory):
    def handler(request):
        method = request.get("method")
        if method == "window.list":
            return True, [
                {
                    "window": 5,
                    "doc": 6,
                    "index": 0,
                    "active": True,
                }
            ]
        if method == "engine.execute":
            return True, {"cell": "A1", "value": "1"}
        if method == "cell.get":
            return True, {"cell": "A1", "value": 1}
        return False, "unexpected"

    server = server_factory(handler=handler)
    client = _make_client(server, window=5, doc=6)
    with client:
        client.set_cell("A1", 1)
        client.get_cell("A1")

    set_request = next(
        request
        for request in server.requests
        if request.get("method") == "engine.execute"
    )
    assert set_request["params"]["window"] == 5
    assert "doc" not in set_request["params"]
    get_request = next(
        request
        for request in server.requests
        if request.get("method") == "cell.get"
    )
    assert get_request["params"]["window"] == 5
    assert "doc" not in get_request["params"]


def test_reconnect_invalidates_automatic_binding_until_rebound(server_factory):
    calls = {"new": 0, "set": 0}

    def handler(request):
        if request.get("method") == "engine.execute":
            params = request.get("params", {})
            command = params.get("command")
            if command == "file.new":
                calls["new"] += 1
                return True, {
                    "index": calls["new"] - 1,
                    "title": f"Book{calls['new']}",
                    "doc": calls["new"],
                    "window": calls["new"],
                }
            if command == "cell.set":
                calls["set"] += 1
                if calls["set"] == 1:
                    return "drop", None
                return True, {"cell": "A1", "value": "1"}
        return False, "unexpected"

    server = server_factory(handler=handler)
    client = _make_client(server)
    client.start()
    try:
        client.new_workbook()
        assert client.window == 1 and client.doc == 1
        with pytest.raises(ConnectionError):
            client.set_cell("A1", 1)
        assert client._socket is None
        client.start()
        assert client.window is None and client.doc is None
        with pytest.raises(ConnectionError, match="re-established"):
            client.set_cell("A1", 1)
        assert client.new_workbook() is True
        assert client.window == 2 and client.doc == 2
        assert client.set_cell("A1", 1) is True
    finally:
        client.stop()


def test_pinned_target_is_revalidated_and_invalidated(server_factory):
    def handler(request):
        if request.get("method") == "window.list":
            return True, []
        if request.get("method") == "engine.execute":
            return True, {"cell": "A1", "value": "1"}
        return False, "unexpected"

    server = server_factory(handler=handler)
    client = _make_client(server, window=5, doc=6)
    client.start()
    try:
        with pytest.raises(ConnectionError, match="no longer open"):
            client.set_cell("A1", 1)
    finally:
        client.stop()


def test_open_workbook_with_warnings_binds_new_identity(server_factory):
    def handler(request):
        method = request.get("method")
        if method == "app.open":
            return True, {
                "index": 1,
                "title": "Legacy.xls",
                "sheets": ["Sheet1"],
                "warnings": ["Formatted text was not imported"],
                "doc": 20,
                "window": 21,
            }
        if method == "engine.execute":
            return True, {"cell": "A1", "value": "1"}
        return False, "unexpected"

    server = server_factory(handler=handler)
    with _make_client(server) as client:
        result = client.open_workbook("Legacy.xls")
        assert result["warnings"] == ["Formatted text was not imported"]
        assert client.window == 21 and client.doc == 20
        client.set_cell("A1", 1)

    set_request = next(
        request
        for request in server.requests
        if request.get("method") == "engine.execute"
    )
    assert set_request["params"]["window"] == 21


def test_save_workbook_without_path_rejects_untitled(server_factory):
    server = server_factory()
    with _make_client(server) as client:
        with pytest.raises(ValueError, match="requires a path"):
            client.save_workbook()
    assert all(
        request.get("method") != "file.save" for request in server.requests
    )


def test_stop_closes_connection(server_factory):
    server = server_factory()
    client = _make_client(server)
    client.start()
    client.stop()
    with pytest.raises(ConnectionError, match="Not connected"):
        client.list_commands()
