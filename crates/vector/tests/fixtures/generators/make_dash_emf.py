#!/usr/bin/env python3
"""Build a small EMF (320x240) with solid and dashed lines.

Lines (all horizontal, drawn left to right):
  y=40   solid black pen, width 4;
  y=120  geometric PS_USERSTYLE pen, width 6, dash/gap entries [8, 6];
  y=180  geometric PS_DASH pen with flat caps, width 4 (GDI pattern: dash 3x
         width, gap 1x width); flat caps keep the gap visible.

The frame is 320x240 pt and the device is 320x240 px, so device units map 1:1
to picture units.
"""

from __future__ import annotations

import struct
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "dash_solid.emf"

WIDTH = 320
HEIGHT = 240
FRAME_W = 11289
FRAME_H = 8467

BLACK = 0x00000000
MAGENTA = 0x00FF00FF
BLUE = 0x00FF0000

PS_GEOMETRIC = 0x10000
PS_USERSTYLE = 7
PS_DASH = 1
PS_ENDCAP_FLAT = 0x0200
PS_JOIN_MITER = 0x2000


def record(typ: int, payload: bytes = b"") -> bytes:
    size = 8 + len(payload)
    assert size % 4 == 0, (typ, size)
    return struct.pack("<II", typ, size) + payload


def count_records(body: bytes) -> int:
    """Physical EMF records in an assembled body (CR-023): entries in the
    generator's list are not records — line() emits two per entry."""
    n = 0
    pos = 0
    while pos + 8 <= len(body):
        n += 1
        pos += struct.unpack_from("<I", body, pos + 4)[0]
    return n


def point(x: int, y: int) -> bytes:
    return struct.pack("<ii", x, y)


def header(n_bytes: int, n_records: int, n_handles: int) -> bytes:
    payload = struct.pack(
        "<4i4iIIIIHHIII2i2iIII2i",
        0, 0, WIDTH, HEIGHT,
        0, 0, FRAME_W, FRAME_H,
        0x464D4520, 0x00010000,
        n_bytes, n_records,
        n_handles, 0,
        0, 0, 0,
        WIDTH, HEIGHT,
        113, 85,
        0, 0, 0,
        112890, 84670,
    )
    return record(1, payload)


def create_pen(handle: int, style: int, width: int, color: int) -> bytes:
    return record(38, struct.pack("<II", handle, style) + point(width, 0) + struct.pack("<I", color))


def ext_create_pen(handle: int, style: int, width: int, color: int, entries: list[int]) -> bytes:
    payload = struct.pack("<IIIII", handle, 0, 0, 0, 0)
    payload += struct.pack("<I", style)
    payload += struct.pack("<I", width)
    payload += struct.pack("<I", 0)  # BS_SOLID
    payload += struct.pack("<I", color)
    payload += struct.pack("<I", 0)  # hatch
    payload += struct.pack("<I", len(entries))
    payload += b"".join(struct.pack("<I", e) for e in entries)
    return record(95, payload)


def select(handle: int) -> bytes:
    return record(37, struct.pack("<I", handle))


def line(x0: int, y0: int, x1: int, y1: int) -> bytes:
    return record(27, point(x0, y0)) + record(54, point(x1, y1))


def main() -> None:
    records: list[bytes] = []
    records.append(record(17, struct.pack("<I", 1)))  # MM_TEXT
    records.append(create_pen(1, 0, 4, BLACK))
    records.append(ext_create_pen(2, PS_GEOMETRIC | PS_USERSTYLE | PS_ENDCAP_FLAT | PS_JOIN_MITER, 6, MAGENTA, [8, 6]))
    # Flat caps so the GDI dash gap is not closed by round-cap overdraw.
    records.append(ext_create_pen(3, PS_GEOMETRIC | PS_DASH | PS_ENDCAP_FLAT, 4, BLUE, []))

    records.append(select(1))
    records.append(line(20, 40, 300, 40))
    records.append(select(2))
    records.append(line(20, 120, 300, 120))
    records.append(select(3))
    records.append(line(20, 180, 300, 180))

    records.append(record(14, struct.pack("<III", 0, 0, 0)))
    body = b"".join(records)
    n_records = 1 + count_records(body)
    emf = header(108 + len(body), n_records, 4) + body
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(emf)
    print(f"wrote {OUT} ({len(emf)} bytes, {n_records} records)")


if __name__ == "__main__":
    main()
