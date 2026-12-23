"""Integration test against a real GridCraft control port.

The test starts ``gridcraft --control PORT`` with a token and temporary
automation roots. It is skipped when the GridCraft executable or a display is
not available.
"""

from __future__ import annotations

import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

import pytest

from gridcraft_mcp import GridCraftClient

TOKEN = "f" * 64


def _find_gridcraft(config) -> str | None:
    explicit = config.getoption("--gridcraft-path") or os.environ.get(
        "GRIDCRAFT_BIN"
    )
    candidate = explicit or shutil.which("gridcraft")
    if not candidate:
        return None
    path = Path(candidate).expanduser()
    if path.is_file() and os.access(path, os.X_OK):
        return str(path.resolve())
    return None


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _wait_for_port(port: int, process: subprocess.Popen, timeout: float = 15.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if process.poll() is not None:
            return False
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                return True
        except OSError:
            time.sleep(0.1)
    return False


def _is_legacy_challenge_server(port: int) -> bool:
    """Detect the pre-challenge protocol reply shape of older GridCraft builds.

    Older builds answer ``auth.challenge`` with ``{"ok": false, "error":
    "authentication required"}`` and no ``id`` field. Any other reply is left
    to the client's normal protocol checks so regressions fail the test.
    """
    nonce = secrets.token_hex(32)
    request = {
        "id": 0,
        "method": "auth.challenge",
        "params": {"clientNonce": nonce},
    }
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2.0) as sock:
            sock.settimeout(2.0)
            sock.sendall(
                (json.dumps(request, separators=(",", ":")) + "\n").encode(
                    "utf-8"
                )
            )
            data = b""
            while b"\n" not in data:
                chunk = sock.recv(4096)
                if not chunk:
                    break
                data += chunk
    except OSError:
        return False
    try:
        reply = json.loads(data.decode("utf-8").strip())
    except (UnicodeDecodeError, json.JSONDecodeError):
        return False
    return (
        isinstance(reply, dict)
        and reply.get("ok") is False
        and reply.get("error") == "authentication required"
        and "id" not in reply
    )


@pytest.mark.integration
def test_real_control_port_round_trip(pytestconfig, tmp_path):
    binary = _find_gridcraft(pytestconfig)
    if binary is None:
        pytest.skip("GridCraft executable not available")
    if (
        sys.platform.startswith("linux")
        and not os.environ.get("DISPLAY")
        and not os.environ.get("WAYLAND_DISPLAY")
    ):
        pytest.skip("GridCraft desktop app needs a display")

    port = _free_port()
    work = tmp_path / "work"
    work.mkdir()
    for name in ("home", "config", "runtime", "cache", "data"):
        (tmp_path / name).mkdir()

    env = os.environ.copy()
    env.update(
        {
            "GRIDCRAFT_CONTROL_TOKEN": TOKEN,
            "GRIDCRAFT_NO_PREFS": "1",
            "HOME": str(tmp_path / "home"),
            "XDG_CONFIG_HOME": str(tmp_path / "config"),
            "XDG_RUNTIME_DIR": str(tmp_path / "runtime"),
            "XDG_CACHE_HOME": str(tmp_path / "cache"),
            "XDG_DATA_HOME": str(tmp_path / "data"),
        }
    )
    command = [
        binary,
        "--control",
        str(port),
        "--control-token",
        TOKEN,
        "--automation-read-root",
        str(work),
        "--automation-write-root",
        str(work),
    ]
    process = subprocess.Popen(
        command,
        env=env,
        cwd=str(work),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        if not _wait_for_port(port, process):
            if process.poll() is not None:
                stderr = process.stderr.read() if process.stderr else ""
                pytest.fail(f"GridCraft did not start: {stderr.strip()[:500]}")
            pytest.fail("GridCraft control port did not open")

        if _is_legacy_challenge_server(port):
            pytest.skip(
                "Installed GridCraft predates auth.challenge; build the "
                "current GridCraft or set GRIDCRAFT_BIN"
            )

        with GridCraftClient(port=port, token=TOKEN, timeout=15.0) as client:
            client.new_workbook()
            client.write_range(
                "A1:B3",
                [["Product", "Sales"], ["Widget A", 10], ["Widget B", 20]],
            )
            assert client.read_range("A1:B3") == [
                ["Product", "Sales"],
                ["Widget A", 10],
                ["Widget B", 20],
            ]
            assert client.evaluate_formula("=SUM(B2:B3)") == 30
            assert client.get_cell("B2")["value"] == 10

            client.format_range("B2:B3", number_format="Currency")
            fmt = client.get_cell("B2")["style"].get("num_fmt", "")
            assert "$" in fmt and "General" != fmt

            table = client.create_table(
                range="A1:B3", name="SalesTable", header=True
            )
            assert table["table"] == "SalesTable"

            chart = client.insert_chart(
                range="A1:B3", chart_type="column", title="Sales"
            )
            assert "chart" in chart

            sorted_info = client.sort_range(
                range="A1:B3", keys=["B desc"], header=True
            )
            assert sorted_info["sorted"] == "A2:B3"

            output = work / "integration.xlsx"
            client.save_workbook(str(output))
            assert output.is_file() and output.stat().st_size > 0
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
