"""Pytest fixtures for the GridCraft control-channel client tests."""

from __future__ import annotations

import hashlib
import hmac
import json
import secrets
import socket
import threading
from typing import Any, Callable, Dict, List, Optional, Tuple

import pytest

DEFAULT_TOKEN = "a" * 64
SERVER_LABEL = b"photocraft-control-v1 server"
CLIENT_LABEL = b"photocraft-control-v1 client"


def _is_hex256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(
        char in "0123456789abcdefABCDEF" for char in value
    )


def _proof(token: str, label: bytes, client_nonce: str, server_nonce: str) -> str:
    message = (
        label
        + b"\n"
        + client_nonce.lower().encode("ascii")
        + b"\n"
        + server_nonce.lower().encode("ascii")
    )
    return hmac.new(
        token.lower().encode("ascii"), message, hashlib.sha256
    ).hexdigest()


class FakeControlServer:
    """A real TCP server speaking the documented control protocol."""

    def __init__(
        self,
        token: str = DEFAULT_TOKEN,
        handler: Optional[Callable[[Dict[str, Any]], Any]] = None,
        bad_server_proof: bool = False,
    ) -> None:
        self.token = token
        self.handler = handler or self.default_handler
        self.bad_server_proof = bad_server_proof
        self.requests: List[Dict[str, Any]] = []
        self._listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._listener.bind(("127.0.0.1", 0))
        self._listener.listen(4)
        self._listener.settimeout(0.2)
        self.port = self._listener.getsockname()[1]
        self._stop_event = threading.Event()
        self._connections: List[socket.socket] = []
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._started = False

    def start(self) -> "FakeControlServer":
        if not self._started:
            self._started = True
            self._thread.start()
        return self

    def stop(self) -> None:
        self._stop_event.set()
        try:
            self._listener.close()
        except OSError:
            pass
        for conn in list(self._connections):
            try:
                conn.close()
            except OSError:
                pass
        if self._started:
            self._thread.join(timeout=2.0)

    def default_handler(self, request: Dict[str, Any]) -> Tuple[Any, Any]:
        method = request.get("method")
        params = request.get("params", {})
        if method == "engine.execute":
            command = params.get("command")
            args = params.get("params", {})
            if command == "cell.set":
                return True, {"cell": args.get("cell"), "value": args.get("input")}
            if command == "file.new":
                return True, {
                    "index": 0,
                    "title": "Book1",
                    "doc": 1,
                    "window": 1,
                }
            if command == "file.open":
                return True, {
                    "index": 0,
                    "title": "book.xlsx",
                    "doc": 1,
                    "window": 1,
                }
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
        if method == "file.save":
            return True, {"path": params.get("path"), "bytes": 10}
        if method == "file.open":
            return True, {"index": 0, "title": "book.xlsx"}
        if method == "app.open":
            return True, {
                "index": 0,
                "title": "book.xlsx",
                "doc": 1,
                "window": 1,
            }
        if method == "engine.commands":
            return True, [{"id": "cell.set", "label": "Set Cell"}]
        if method == "document.inspect":
            return True, {"title": "Book1", "path": None, "sheets": []}
        if method == "window.list":
            return True, [
                {
                    "window": 1,
                    "doc": 1,
                    "index": 0,
                    "title": "Book1",
                    "dirty": False,
                    "active": True,
                    "hidden": False,
                }
            ]
        return False, f"unknown method `{method}`"

    def _send(self, conn: socket.socket, reply: Dict[str, Any]) -> None:
        conn.sendall((json.dumps(reply) + "\n").encode("utf-8"))

    def _serve(self) -> None:
        while not self._stop_event.is_set():
            try:
                conn, _ = self._listener.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            self._connections.append(conn)
            with conn:
                try:
                    self._serve_connection(conn)
                except (OSError, socket.timeout):
                    pass

    def _serve_connection(self, conn: socket.socket) -> None:
        conn.settimeout(5.0)
        reader = conn.makefile("rb")
        challenge: Optional[Tuple[str, str]] = None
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
            method = request.get("method")
            params = request.get("params") or {}
            if not authenticated:
                if method == "auth.challenge":
                    client_nonce = params.get("clientNonce")
                    if not _is_hex256(client_nonce):
                        self._send(
                            conn,
                            {
                                "id": request_id,
                                "ok": False,
                                "error": "authentication required",
                            },
                        )
                        return
                    server_nonce = secrets.token_hex(32)
                    server_proof = _proof(
                        self.token,
                        SERVER_LABEL,
                        client_nonce,
                        server_nonce,
                    )
                    if self.bad_server_proof:
                        server_proof = "0" * 64
                    challenge = (client_nonce, server_nonce)
                    self._send(
                        conn,
                        {
                            "id": request_id,
                            "ok": True,
                            "result": {
                                "serverNonce": server_nonce,
                                "serverProof": server_proof,
                            },
                        },
                    )
                    continue
                if method == "auth" and challenge is not None:
                    supplied = params.get("proof")
                    expected = _proof(
                        self.token, CLIENT_LABEL, challenge[0], challenge[1]
                    )
                    if isinstance(supplied, str) and hmac.compare_digest(
                        expected, supplied.lower()
                    ):
                        authenticated = True
                        self._send(
                            conn,
                            {
                                "id": request_id,
                                "ok": True,
                                "result": {"authenticated": True},
                            },
                        )
                        continue
                    self._send(
                        conn,
                        {
                            "id": request_id,
                            "ok": False,
                            "error": "authentication required",
                        },
                    )
                    return
                self._send(
                    conn,
                    {
                        "id": request_id,
                        "ok": False,
                        "error": "authentication required",
                    },
                )
                return
            try:
                ok, payload = self.handler(request)
            except Exception as exc:  # pragma: no cover - test server guard
                ok, payload = False, str(exc)
            if ok == "drop":
                return
            if ok:
                reply = {"id": request_id, "ok": True, "result": payload}
            else:
                reply = {"id": request_id, "ok": False, "error": payload}
            self._send(conn, reply)


@pytest.fixture
def server_factory():
    servers: List[FakeControlServer] = []

    def make(
        token: str = DEFAULT_TOKEN,
        handler=None,
        bad_server_proof: bool = False,
    ) -> FakeControlServer:
        server = FakeControlServer(
            token=token,
            handler=handler,
            bad_server_proof=bad_server_proof,
        ).start()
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
