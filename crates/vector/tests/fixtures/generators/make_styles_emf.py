#!/usr/bin/env python3
"""Build a compact style fixture EMF (480x400) for the proof renderer.

Cases, all in 100% device coordinates:
  fills   four 80x80 squares with a nested 40x40 contour:
            (20,20)  NonZero, same winding       -> centre filled
            (120,20) NonZero, opposite winding   -> centre hole
            (220,20) EvenOdd, same winding       -> centre hole
            (320,20) EvenOdd, opposite winding   -> centre hole
  caps    three 12-wide horizontal lines x=40..140:
            y=130 flat, y=160 round, y=190 square
  joins   12-wide right angles, corner at:
            (100,230) bevel, (220,230) round, (340,230) miter,
            (100,310) miter join with SETMITERLIMIT 1 -> bevel
  widths  horizontal lines x=200..460:
            y=340 cosmetic hairline, y=365 geometric pen width 2

The frame is 480x400 pt and the device 480x400 px, so units map 1:1.
"""

from __future__ import annotations

import struct
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "styles.emf"

WIDTH = 480
HEIGHT = 400
FRAME_W = 16933  # 480 pt in 0.01 mm
FRAME_H = 14111  # 400 pt

BLACK = 0x00000000
ORANGE = 0x000080FF  # RGB(255,128,0)

PS_GEOMETRIC = 0x10000
PS_ENDCAP_ROUND = 0x0000
PS_ENDCAP_SQUARE = 0x0100
PS_ENDCAP_FLAT = 0x0200
PS_JOIN_ROUND = 0x0000
PS_JOIN_BEVEL = 0x1000
PS_JOIN_MITER = 0x2000


def record(typ: int, payload: bytes = b"") -> bytes:
    size = 8 + len(payload)
    assert size % 4 == 0, (typ, size)
    return struct.pack("<II", typ, size) + payload


def count_records(body: bytes) -> int:
    """Physical EMF records in an assembled body (CR-025): fill_path() and
    stroke_path() return many concatenated records per list entry."""
    n = 0
    pos = 0
    while pos + 8 <= len(body):
        n += 1
        pos += struct.unpack_from("<I", body, pos + 4)[0]
    return n


def point(x: int, y: int) -> bytes:
    return struct.pack("<ii", x, y)


def rect(l: int, t: int, r: int, b: int) -> bytes:
    return struct.pack("<4i", l, t, r, b)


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
        169, 141,
        0, 0, 0,
        169333, 141111,
    )
    return record(1, payload)


def ext_pen(handle: int, style: int, width: int, color: int, entries: list[int] | None = None) -> bytes:
    entries = entries or []
    payload = struct.pack("<IIIII", handle, 0, 0, 0, 0)
    payload += struct.pack("<I", style)
    payload += struct.pack("<I", width)
    payload += struct.pack("<I", 0)  # BS_SOLID
    payload += struct.pack("<I", color)
    payload += struct.pack("<I", 0)  # hatch
    payload += struct.pack("<I", len(entries))
    payload += b"".join(struct.pack("<I", e) for e in entries)
    return record(95, payload)


def create_brush(handle: int, color: int) -> bytes:
    return record(39, struct.pack("<IIII", handle, 0, color, 0))


def select(handle: int) -> bytes:
    return record(37, struct.pack("<I", handle))


def bounds(points: list[tuple[int, int]]) -> tuple[int, int, int, int]:
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    return min(xs), min(ys), max(xs), max(ys)


def contour(points: list[tuple[int, int]]) -> bytes:
    out = record(27, point(*points[0]))
    for p in points[1:]:
        out += record(54, point(*p))
    return out + record(61)


def fill_path(contours: list[list[tuple[int, int]]], mode: int) -> bytes:
    all_points = [p for c in contours for p in c]
    out = record(19, struct.pack("<I", mode))  # ALTERNATE=1, WINDING=2
    out += record(59)
    for c in contours:
        out += contour(c)
    out += record(60)
    out += record(62, rect(*bounds(all_points)))
    return out


def stroke_path(handle: int, points: list[tuple[int, int]], miter: int | None = None) -> bytes:
    out = select(handle)
    if miter is not None:
        out += record(58, struct.pack("<I", miter))
    out += record(59)
    out += record(27, point(*points[0]))
    for p in points[1:]:
        out += record(54, point(*p))
    out += record(60)
    out += record(64, rect(*bounds(points)))
    return out


def square(x: int, y: int, side: int) -> list[tuple[int, int]]:
    return [(x, y), (x + side, y), (x + side, y + side), (x, y + side)]


def main() -> None:
    records: list[bytes] = [record(17, struct.pack("<I", 1))]  # MM_TEXT

    # Handles: 1-3 caps, 4-7 joins, 8 hairline, 9 thin geometric, 10 brush.
    records.append(ext_pen(1, PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_ROUND, 12, BLACK))
    records.append(ext_pen(2, PS_GEOMETRIC | PS_ENDCAP_ROUND | PS_JOIN_ROUND, 12, BLACK))
    records.append(ext_pen(3, PS_GEOMETRIC | PS_ENDCAP_SQUARE | PS_JOIN_ROUND, 12, BLACK))
    records.append(ext_pen(4, PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_BEVEL, 12, BLACK))
    records.append(ext_pen(5, PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_ROUND, 12, BLACK))
    records.append(ext_pen(6, PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_MITER, 12, BLACK))
    records.append(ext_pen(7, PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_MITER, 12, BLACK))
    records.append(ext_pen(8, PS_ENDCAP_FLAT | PS_JOIN_ROUND, 1, BLACK))  # cosmetic
    records.append(ext_pen(9, PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_ROUND, 2, BLACK))
    records.append(create_brush(10, ORANGE))

    # --- fill rules ---------------------------------------------------------
    records.append(select(10))
    cases = [
        (20, 2, False),   # NonZero, same winding
        (120, 2, True),   # NonZero, opposite winding
        (220, 1, False),  # EvenOdd, same winding
        (320, 1, True),   # EvenOdd, opposite winding
    ]
    for x, mode, opposite in cases:
        outer = square(x, 20, 80)
        inner = square(x + 20, 40, 40)
        if opposite:
            inner = list(reversed(inner))
        records.append(fill_path([outer, inner], mode))

    # --- caps ---------------------------------------------------------------
    for handle, y in ((1, 130), (2, 160), (3, 190)):
        records.append(stroke_path(handle, [(40, y), (140, y)]))

    # --- joins --------------------------------------------------------------
    for handle, cx, cy, miter in ((4, 100, 230, None), (5, 220, 230, None), (6, 340, 230, None), (7, 100, 310, 1)):
        records.append(stroke_path(handle, [(cx - 60, cy), (cx, cy), (cx, cy + 60)], miter))

    # --- widths -------------------------------------------------------------
    records.append(stroke_path(8, [(200, 340), (460, 340)]))
    records.append(stroke_path(9, [(200, 365), (460, 365)]))

    records.append(record(14, struct.pack("<III", 0, 0, 0)))
    body = b"".join(records)
    n_records = 1 + count_records(body)
    emf = header(108 + len(body), n_records, 11) + body
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(emf)
    print(f"wrote {OUT} ({len(emf)} bytes, {n_records} records)")


if __name__ == "__main__":
    main()
