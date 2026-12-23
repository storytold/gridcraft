"""Python client for the GridCraft control channel.

The client speaks newline-delimited JSON to a running GridCraft window started
with ``--control PORT`` (or published by the open window). Every connection
authenticates with the app token before any other request is sent. See
``docs/control-protocol.md`` in the GridCraft repository for the protocol.
"""

from __future__ import annotations

import json
import os
import socket
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Union

from gridcraft_mcp.exceptions import CommandError, ConnectionError, GridCraftError

__all__ = [
    "GridCraftClient",
    "GridCraftError",
    "ConnectionError",
    "CommandError",
    "default_settings_dir",
    "default_token_file",
    "discover_token",
]

TOKEN_ENV = "GRIDCRAFT_CONTROL_TOKEN"
TOKEN_FILE_NAME = "agent-control.token"
DEFAULT_PORT = 7979
MAX_REPLY_BYTES = 16 * 1024 * 1024

_NAMED_NUMBER_FORMATS = {
    "general": "General",
    "number": "Number",
    "currency": "Currency",
    "accounting": "Accounting",
    "short date": "Short Date",
    "long date": "Long Date",
    "time": "Time",
    "percentage": "Percentage",
    "fraction": "Fraction",
    "scientific": "Scientific",
    "text": "Text",
}


def default_settings_dir() -> Path:
    """Return the per-user GridCraft settings folder for this platform."""
    if sys.platform == "win32":
        base = os.environ.get("APPDATA")
        if base:
            return Path(base) / "GridCraft"
        return Path.home() / "AppData" / "Roaming" / "GridCraft"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "GridCraft"
    base = os.environ.get("XDG_CONFIG_HOME")
    root = Path(base) if base else Path.home() / ".config"
    return root / "gridcraft"


def default_token_file() -> Path:
    """Return the default path of the app's control token file."""
    return default_settings_dir() / TOKEN_FILE_NAME


def discover_token(
    port: int = DEFAULT_PORT,
    token: Optional[str] = None,
    token_file: Optional[Union[str, os.PathLike[str]]] = None,
) -> str:
    """Find the control token for a GridCraft control port.

    The lookup order is: an explicit ``token`` argument, the
    ``GRIDCRAFT_CONTROL_TOKEN`` environment variable, an explicit
    ``token_file``, the app's settings token file, and finally the legacy
    ``$XDG_RUNTIME_DIR/gridcraft/control-<port>.token`` file.
    """
    if token and token.strip():
        return token.strip()

    env = os.environ.get(TOKEN_ENV)
    if env and env.strip():
        return env.strip()

    candidates: List[Path] = []
    if token_file is not None:
        candidates.append(Path(token_file).expanduser())
    else:
        candidates.append(default_token_file())
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if runtime:
            candidates.append(
                Path(runtime) / "gridcraft" / f"control-{port}.token"
            )

    for path in candidates:
        try:
            value = path.read_text(encoding="utf-8").strip()
        except OSError:
            continue
        if value:
            return value

    raise ConnectionError(
        "No GridCraft control token found. Pass token= or token_file=, "
        f"set {TOKEN_ENV}, or start GridCraft so it creates "
        f"{default_token_file()}."
    )


def _cell_input(value: Any) -> str:
    """Convert a Python value to the text ``cell.set`` expects as input."""
    if value is None:
        return ""
    if isinstance(value, bool):
        return "TRUE" if value else "FALSE"
    return str(value)


def _column_letter(index: int) -> str:
    """Convert a zero-based column index to an A1 column letter."""
    if index < 0:
        raise ValueError("Column index must be zero or greater")
    letters = ""
    n = index + 1
    while n > 0:
        n, rem = divmod(n - 1, 26)
        letters = chr(ord("A") + rem) + letters
    return letters


class GridCraftClient:
    """Client for one GridCraft control port.

    Use the client as a context manager or call :meth:`start` and
    :meth:`stop` explicitly. The connection is authenticated in
    :meth:`start` before any request is sent.
    """

    def __init__(
        self,
        port: int = DEFAULT_PORT,
        host: str = "127.0.0.1",
        token: Optional[str] = None,
        token_file: Optional[Union[str, os.PathLike[str]]] = None,
        timeout: float = 65.0,
    ) -> None:
        self.port = int(port)
        self.host = host
        self.token = token
        self.token_file = token_file
        self.timeout = float(timeout)
        self.process = None
        self._request_id = 1
        self._socket: Optional[socket.socket] = None
        self._buffer = b""

    def __enter__(self) -> "GridCraftClient":
        self.start()
        return self

    def __exit__(self, exc_type: Any, exc_val: Any, exc_tb: Any) -> None:
        self.stop()

    def start(self) -> "GridCraftClient":
        """Connect to the control port and authenticate."""
        if self._socket is not None:
            return self

        control_token = discover_token(self.port, self.token, self.token_file)
        sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        try:
            sock.connect((self.host, self.port))
        except OSError as exc:
            sock.close()
            raise ConnectionError(
                f"Could not connect to GridCraft at {self.host}:{self.port}: {exc}"
            ) from exc

        self._socket = sock
        self._buffer = b""
        try:
            self._authenticate(control_token)
        except Exception:
            self.stop()
            raise
        return self

    def stop(self) -> None:
        """Close the control connection."""
        if self._socket is not None:
            try:
                self._socket.close()
            finally:
                self._socket = None
                self._buffer = b""

    def _read_reply(self) -> Dict[str, Any]:
        """Read one newline-delimited JSON reply from the control port."""
        if self._socket is None:
            raise ConnectionError("Not connected")
        while b"\n" not in self._buffer:
            chunk = self._socket.recv(65536)
            if not chunk:
                raise ConnectionError("GridCraft closed the connection")
            self._buffer += chunk
            if len(self._buffer) > MAX_REPLY_BYTES:
                raise ConnectionError("GridCraft reply exceeds the size limit")
        raw, self._buffer = self._buffer.split(b"\n", 1)
        raw = raw.strip()
        if not raw:
            return self._read_reply()
        try:
            message = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise ConnectionError(f"Invalid reply from GridCraft: {exc}") from exc
        if not isinstance(message, dict):
            raise ConnectionError("Invalid reply from GridCraft: expected an object")
        return message

    def _send_line(self, payload: Dict[str, Any]) -> None:
        if self._socket is None:
            raise ConnectionError("Not connected")
        try:
            line = json.dumps(payload, separators=(",", ":")) + "\n"
            self._socket.sendall(line.encode("utf-8"))
        except OSError as exc:
            raise ConnectionError(f"Could not send request to GridCraft: {exc}") from exc

    def _authenticate(self, token: str) -> None:
        self._send_line(
            {"id": 0, "method": "auth", "params": {"token": token}}
        )
        reply = self._read_reply()
        if reply.get("ok") is not True:
            error = reply.get("error", "authentication failed")
            raise ConnectionError(f"GridCraft refused the control token: {error}")

    def _request(self, method: str, params: Optional[Dict[str, Any]] = None) -> Any:
        """Send one control-protocol request and return its result."""
        if self._socket is None:
            raise ConnectionError("Not connected")

        request_id = self._request_id
        self._request_id += 1
        payload: Dict[str, Any] = {
            "id": request_id,
            "method": method,
            "params": params if params is not None else {},
        }
        self._send_line(payload)
        reply = self._read_reply()

        if reply.get("id") != request_id:
            raise ConnectionError(
                f"GridCraft replied to request {reply.get('id')!r}, "
                f"expected {request_id}"
            )
        if reply.get("ok") is not True:
            error = reply.get("error", "unknown error")
            raise CommandError(str(error), method, reply)
        return reply.get("result")

    def _engine(self, command: str, **params: Any) -> Any:
        """Run one engine command through ``engine.execute``."""
        return self._request(
            "engine.execute", {"command": command, "params": params}
        )

    # ---- Protocol and workbook inspection ---------------------------------

    def execute_command(self, command: str, **params: Any) -> Any:
        """Run any GridCraft engine command and return its result."""
        return self._engine(command, **params)

    def list_commands(self, search: Optional[str] = None) -> List[Dict[str, Any]]:
        """Return the engine commands, optionally filtered by ``search``."""
        params: Dict[str, Any] = {}
        if search:
            params["search"] = search
        return self._request("engine.commands", params)

    def inspect_workbook(self) -> Dict[str, Any]:
        """Return a summary of the active workbook."""
        return self._request("document.inspect")

    # ---- Files -------------------------------------------------------------

    def new_workbook(self, sample: Optional[str] = None) -> bool:
        """Create a blank or sample workbook."""
        params: Dict[str, Any] = {}
        if sample is not None:
            params["sample"] = sample
        return bool(self._engine("file.new", **params))

    def open_workbook(
        self, path: Union[str, os.PathLike[str]], password: Optional[str] = None
    ) -> Any:
        """Open a workbook or data file."""
        params: Dict[str, Any] = {"path": str(path)}
        if password is not None:
            params["password"] = password
        return self._request("app.open", params)

    def save_workbook(
        self, path: Optional[Union[str, os.PathLike[str]]] = None
    ) -> Any:
        """Save the active workbook, optionally to ``path``."""
        params: Dict[str, Any] = {}
        if path is not None:
            params["path"] = str(path)
        return self._request("app.save", params)

    def export_csv(
        self,
        path: Union[str, os.PathLike[str]],
        sheet: Optional[Union[str, int]] = None,
        values: Optional[bool] = None,
    ) -> Dict[str, Any]:
        """Export the active sheet to a CSV file."""
        params: Dict[str, Any] = {"path": str(path)}
        if sheet is not None:
            params["sheet"] = sheet
        if values is not None:
            params["values"] = values
        return self._engine("file.exportCsv", **params)

    # ---- Cells and ranges --------------------------------------------------

    def set_cell(
        self,
        cell: str,
        value: Any,
        sheet: Optional[Union[str, int]] = None,
    ) -> bool:
        """Enter a value or formula into one cell."""
        params: Dict[str, Any] = {"cell": cell, "input": _cell_input(value)}
        if sheet is not None:
            params["sheet"] = sheet
        return bool(self._engine("cell.set", **params))

    def get_cell(
        self,
        cell: Optional[str] = None,
        sheet: Optional[Union[str, int]] = None,
    ) -> Dict[str, Any]:
        """Return value, formula, text and style for one cell."""
        params: Dict[str, Any] = {}
        if cell is not None:
            params["cell"] = cell
        if sheet is not None:
            params["sheet"] = sheet
        return self._request("cell.get", params)

    def read_range(
        self,
        range: Optional[str] = None,
        sheet: Optional[Union[str, int]] = None,
        formulas: bool = False,
        formatted: bool = False,
    ) -> List[List[Any]]:
        """Read a range with the documented ``sheet.read`` method."""
        params: Dict[str, Any] = {}
        if range is not None:
            params["range"] = range
        if sheet is not None:
            params["sheet"] = sheet
        if formulas:
            params["formulas"] = True
        if formatted:
            params["formatted"] = True
        result = self._request("sheet.read", params)
        if isinstance(result, dict):
            return result.get("values", [])
        return result

    def write_range(
        self,
        range: str,
        values: Sequence[Sequence[Any]],
        parse: bool = True,
        sheet: Optional[Union[str, int]] = None,
    ) -> Dict[str, Any]:
        """Write a 2-D array of values or formulas into a range."""
        params: Dict[str, Any] = {
            "range": range,
            "values": [list(row) for row in values],
            "parse": parse,
        }
        if sheet is not None:
            params["sheet"] = sheet
        return self._engine("range.setValues", **params)

    def evaluate_formula(
        self, formula: str, cell: Optional[str] = None
    ) -> Any:
        """Evaluate a formula without changing the sheet."""
        params: Dict[str, Any] = {"formula": formula}
        if cell is not None:
            params["cell"] = cell
        return self._engine("formulas.evaluate", **params)

    # ---- Formatting --------------------------------------------------------

    def format_range(
        self,
        range: Optional[str] = None,
        *,
        bold: Optional[bool] = None,
        italic: Optional[bool] = None,
        underline: Optional[Union[bool, str]] = None,
        font_name: Optional[str] = None,
        font_size: Optional[Union[int, float]] = None,
        font_color: Optional[str] = None,
        fill_color: Optional[str] = None,
        number_format: Optional[str] = None,
        horizontal_align: Optional[str] = None,
        wrap_text: Optional[bool] = None,
        borders: Optional[Union[str, Dict[str, Any]]] = None,
        sheet: Optional[Union[str, int]] = None,
    ) -> Dict[str, Any]:
        """Apply cell formatting by composing the ``home.*`` commands."""
        results: Dict[str, Any] = {}

        def base() -> Dict[str, Any]:
            params: Dict[str, Any] = {}
            if range is not None:
                params["range"] = range
            if sheet is not None:
                params["sheet"] = sheet
            return params

        def run(command: str, **extra: Any) -> None:
            params = base()
            params.update(extra)
            results[command] = self._engine(command, **params)

        if bold is not None:
            run("home.bold", on=bool(bold))
        if italic is not None:
            run("home.italic", on=bool(italic))
        if underline is not None:
            if isinstance(underline, str):
                run("home.underline", on=True, style=underline)
            else:
                run("home.underline", on=bool(underline))
        if font_name is not None:
            run("home.fontName", name=font_name)
        if font_size is not None:
            run("home.fontSize", size=font_size)
        if font_color is not None:
            run("home.fontColor", color=font_color)
        if fill_color is not None:
            run("home.fillColor", color=fill_color)
        if number_format is not None:
            named = _NAMED_NUMBER_FORMATS.get(number_format.strip().lower())
            if named is not None:
                run("home.numberFormat", format=named)
            else:
                run("home.numberFormat", code=number_format)
        if horizontal_align is not None:
            align = {
                "left": "home.alignLeft",
                "center": "home.alignCenter",
                "right": "home.alignRight",
                "justify": "home.justify",
            }.get(horizontal_align.strip().lower())
            if align is None:
                raise ValueError(
                    f"Unsupported horizontal_align: {horizontal_align!r}"
                )
            run(align)
        if wrap_text is not None:
            run("home.wrapText", on=bool(wrap_text))
        if borders is not None:
            if isinstance(borders, str):
                run("home.borders", preset=borders)
            else:
                run("home.borders", **dict(borders))
        return results

    def add_conditional_format(
        self,
        range: str,
        rule: Dict[str, Any],
        sheet: Optional[Union[str, int]] = None,
    ) -> Any:
        """Add a conditional formatting rule to a range."""
        params: Dict[str, Any] = {"range": range, "rule": rule}
        if sheet is not None:
            params["sheet"] = sheet
        return self._engine("home.conditionalFormat", **params)

    # ---- Tables, charts and sorting ---------------------------------------

    def create_table(
        self,
        range: Optional[str] = None,
        name: Optional[str] = None,
        style: Optional[str] = None,
        header: bool = True,
        has_headers: Optional[bool] = None,
        sheet: Optional[Union[str, int]] = None,
    ) -> Dict[str, Any]:
        """Turn a range into a structured table."""
        if has_headers is not None:
            header = bool(has_headers)
        params: Dict[str, Any] = {"header": bool(header)}
        if range is not None:
            params["range"] = range
        if name is not None:
            params["name"] = name
        if style is not None:
            params["style"] = style
        if sheet is not None:
            params["sheet"] = sheet
        return self._engine("insert.table", **params)

    def insert_chart(
        self,
        range: Optional[str] = None,
        chart_type: Optional[str] = None,
        title: Optional[str] = None,
        subtype: Optional[str] = None,
        at: Optional[str] = None,
        width: Optional[Union[int, float]] = None,
        height: Optional[Union[int, float]] = None,
        sheet: Optional[Union[str, int]] = None,
        *,
        type: Optional[str] = None,
    ) -> Dict[str, Any]:
        """Insert a chart for a range."""
        kind = chart_type or type or "column"
        params: Dict[str, Any] = {"type": kind}
        if range is not None:
            params["range"] = range
        if title is not None:
            params["title"] = title
        if subtype is not None:
            params["subtype"] = subtype
        if at is not None:
            params["at"] = at
        if width is not None:
            params["width"] = width
        if height is not None:
            params["height"] = height
        if sheet is not None:
            params["sheet"] = sheet
        return self._engine("insert.chart", **params)

    def sort_range(
        self,
        range: Optional[str] = None,
        keys: Optional[Sequence[Union[str, Dict[str, Any]]]] = None,
        header: Optional[bool] = None,
        sheet: Optional[Union[str, int]] = None,
        *,
        sort_by: Optional[Sequence[Union[str, Dict[str, Any]]]] = None,
    ) -> Dict[str, Any]:
        """Sort a range with ``data.sort``.

        Keys may be strings such as ``"B"`` or ``"B desc"``, or mappings with
        ``column`` (letter or zero-based index) and ``order`` (``asc``/``desc``,
        also accepting ``ascending``/``descending``).
        """
        raw_keys = keys if keys is not None else sort_by
        if not raw_keys:
            raise ValueError("sort_range requires at least one sort key")

        normalised: List[Dict[str, Any]] = []
        for key in raw_keys:
            if isinstance(key, str):
                parts = key.split()
                column = parts[0]
                order = parts[1].lower() if len(parts) > 1 else "asc"
                normalised.append(
                    {
                        "column": column,
                        "order": "desc" if order.startswith("desc") else "asc",
                    }
                )
                continue
            if not isinstance(key, dict):
                raise TypeError(f"Unsupported sort key: {key!r}")
            item = dict(key)
            column = item.get("column")
            if isinstance(column, int):
                item["column"] = _column_letter(column)
            order = str(item.get("order", "asc")).lower()
            item["order"] = "desc" if order.startswith("desc") else "asc"
            normalised.append(item)

        params: Dict[str, Any] = {"keys": normalised}
        if range is not None:
            params["range"] = range
        if header is not None:
            params["header"] = bool(header)
        if sheet is not None:
            params["sheet"] = sheet
        return self._engine("data.sort", **params)
