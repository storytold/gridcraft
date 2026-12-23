"""Pytest fixtures for the GridCraft control-channel client tests."""

from __future__ import annotations

import json
import socket
import threading
from typing import Any, Callable, Dict, List, Optional, Tuple

import pytest

DEFAULT_TOKEN = "a" * 64


class FakeControlServer:
    """A real TCP server speaking the documented control protocol."""

    def __init__(
        self,
        token: str = DEFAULT_TOKEN,
        handler: Optional[Callable[[Dict[str, Any]], Any]] = None,
    ) -> None:
        self.token = token
        self.handler = handler or self.default_handler
        self.requests: List[Dict[str, Any]] = []
        self.error: Optional[BaseException] = None
        self._listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._listener.bind(("127.0.0.1", 0))
        self._listener.listen(1)
        self._listener.settimeout(5.0)
        self.port = self._listener.getsockname()[1]
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._started = False

    def start(self) -> "FakeControlServer":
        if not self._started:
            self._started = True
            self._thread.start()
        return self

    def stop(self) -> None:
        try:
            self._listener.close()
        except OSError:
            pass
        if self._started:
            self._thread.join(timeout=2.0)

    def default_handler(self, request: Dict[str, Any]) -> Tuple[bool, Any]:
        method = request.get("method")
        params = request.get("params", {})
        if method == "engine.execute":
            command = params.get("command")
            args = params.get("params", {})
            if command == "cell.set":
                return True, {"cell": args.get("cell"), "value": args.get("input")}
            if command == "file.new":
                return True, {"index": 0, "title": "Book1"}
            if command == "range.setValues":
                cells = sum(len(row) for row in args.get("values", []))
                return True, {
                    "cells": cells,
                    "convertedCount": 0,
                    "converted": [],
                }
            if command == "formulas.evaluate":
                formula = str(args.get("formula", ""))
                if formula == "=SUM(A1:A3)":
                    return True, 60
                return True, 42
            if command == "insert.table":
                return True, {
                    "table": args.get("name", "Table1"),
                    "range": args.get("range", "A1:B2"),
                }
            if command == "insert.chart":
                return True, {"chart": 1}
            if command == "data.sort":
                return True, {"sorted": args.get("range", "A1:B2")}
            if command == "file.exportCsv":
                return True, {"path": args.get("path"), "bytes": 12}
            return True, None
        if method == "sheet.read":
            return True, {
                "range": params.get("range", "A1:B2"),
                "sheet": params.get("sheet", "Sheet1"),
                "values": [["Product", "Sales"], ["Widget", 100]],
            }
        if method == "cell.get":
            cell = params.get("cell", "A1")
            return True, {
                "cell": cell,
                "value": 100,
                "type": "number",
                "formula": None,
                "text": "100",
                "style": {},
            }
        if method in ("app.save", "app.open"):
            return True, {"path": params.get("path")}
        if method == "engine.commands":
            return True, [{"id": "cell.set", "label": "Set Cell"}]
        if method == "document.inspect":
            return True, {"title": "Book1", "sheets": []}
        return False, f"unknown method `{method}`"

    def _serve(self) -> None:
        try:
            conn, _ = self._listener.accept()
        except (OSError, socket.timeout) as exc:
            self.error = exc
            return
        with conn:
            reader = conn.makefile("rb")
            authenticated = False
            for raw in reader:
                line = raw.decode("utf-8").strip()
                if not line:
                    continue
                try:
                    request = json.loads(line)
                except json.JSONDecodeError:
                    continue
                self.requests.append(request)
                request_id = request.get("id")
                if request.get("method") == "auth":
                    token = request.get("params", {}).get("token")
                    if token == self.token:
                        authenticated = True
                        reply = {"id": request_id, "ok": True, "result": None}
                    else:
                        reply = {
                            "id": request_id,
                            "ok": False,
                            "error": "authentication required",
                        }
                    conn.sendall(
                        (json.dumps(reply) + "\n").encode("utf-8")
                    )
                    if not authenticated:
                        break
                    continue
                if not authenticated:
                    reply = {
                        "id": request_id,
                        "ok": False,
                        "error": "authentication required",
                    }
                    conn.sendall((json.dumps(reply) + "\n").encode("utf-8"))
                    break
                try:
                    ok, payload = self.handler(request)
                except Exception as exc:  # pragma: no cover - test server guard
                    ok, payload = False, str(exc)
                if ok:
                    reply = {"id": request_id, "ok": True, "result": payload}
                else:
                    reply = {"id": request_id, "ok": False, "error": payload}
                conn.sendall((json.dumps(reply) + "\n").encode("utf-8"))


@pytest.fixture
def server_factory():
    servers: List[FakeControlServer] = []

    def make(token: str = DEFAULT_TOKEN, handler=None) -> FakeControlServer:
        server = FakeControlServer(token=token, handler=handler).start()
        servers.append(server)
        return server

    yield make
    for server in servers:
        server.stop()


def pytest_addoption(parser):
    parser.addoption(
        "--gridcraft-path",
        default=None,
        help="Path to the GridCraft executable for integration tests",
    )
