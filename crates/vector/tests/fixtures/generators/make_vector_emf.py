#!/usr/bin/env python3
"""Build a small synthetic vector EMF (320x240) for the proof renderer.

Contents:
  - asymmetric triangle, solid red fill;
  - closed rectangle contour, solid green stroke (no fill);
  - separate horizontal line, solid blue stroke;
  - the rest of the canvas is left unpainted (transparent).

The EMF is written by hand: EMR_HEADER plus standard GDI records. The frame is
320x240 pt (11289x8467 hundredths of a millimetre) and the device is 320x240 px
with matching micrometre extents, so device units map 1:1 to picture units.
"""

from __future__ import annotations

import struct
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "vector_simple.emf"

WIDTH = 320
HEIGHT = 240
FRAME_W = 11289  # 320 pt in 0.01 mm
FRAME_H = 8467   # 240 pt in 0.01 mm

# COLORREF is 0x00BBGGRR.
RED = 0x000000FF
GREEN = 0x0000FF00
BLUE = 0x00FF0000


def record(typ: int, payload: bytes = b"") -> bytes:
    size = 8 + len(payload)
    assert size % 4 == 0, (typ, size)
    return struct.pack("<II", typ, size) + payload


def point(x: int, y: int) -> bytes:
    return struct.pack("<ii", x, y)


def rect(l: int, t: int, r: int, b: int) -> bytes:
    return struct.pack("<4i", l, t, r, b)


def header(n_bytes: int, n_records: int, n_handles: int) -> bytes:
    payload = struct.pack(
        "<4i4iIIIIHHIII2i2iIII2i",
        0, 0, WIDTH, HEIGHT,          # rclBounds (device units)
        0, 0, FRAME_W, FRAME_H,       # rclFrame (0.01 mm)
        0x464D4520, 0x00010000,       # signature, version
        n_bytes, n_records,
        n_handles, 0,
        0, 0, 0,                     # description, palette
        WIDTH, HEIGHT,               # szlDevice
        113, 85,                     # szlMillimeters
        0, 0, 0,                     # pixel format, OpenGL
        112890, 84670,               # szlMicrometres (exact 320x240 pt device)
    )
    return record(1, payload)


def main() -> None:
    records: list[bytes] = []
    records.append(record(17, struct.pack("<I", 1)))  # SETMAPMODE MM_TEXT
    records.append(record(19, struct.pack("<I", 2)))  # SETPOLYFILLMODE WINDING

    # --- filled asymmetric triangle -----------------------------------------
    records.append(record(39, struct.pack("<IIII", 1, 0, RED, 0)))  # CREATEBRUSHINDIRECT
    records.append(record(37, struct.pack("<I", 1)))                # SELECTOBJECT brush
    records.append(record(59))                                     # BEGINPATH
    records.append(record(27, point(20, 20)))                       # MOVETOEX
    records.append(record(54, point(140, 20)))                      # LINETO
    records.append(record(54, point(60, 120)))                      # LINETO
    records.append(record(61))                                     # CLOSEFIGURE
    records.append(record(60))                                     # ENDPATH
    records.append(record(62, rect(15, 15, 145, 125)))              # FILLPATH

    # --- closed contour, stroked only ---------------------------------------
    records.append(record(38, struct.pack("<II", 2, 0) + point(4, 0) + struct.pack("<I", GREEN)))
    records.append(record(37, struct.pack("<I", 2)))                # SELECTOBJECT pen
    records.append(record(59))
    records.append(record(27, point(180, 30)))
    records.append(record(54, point(300, 30)))
    records.append(record(54, point(300, 130)))
    records.append(record(54, point(180, 130)))
    records.append(record(61))
    records.append(record(60))
    records.append(record(64, rect(176, 26, 304, 134)))             # STROKEPATH

    # --- separate straight line ---------------------------------------------
    records.append(record(38, struct.pack("<II", 3, 0) + point(5, 0) + struct.pack("<I", BLUE)))
    records.append(record(37, struct.pack("<I", 3)))
    records.append(record(27, point(30, 200)))
    records.append(record(54, point(290, 200)))

    records.append(record(14, struct.pack("<III", 0, 0, 0)))        # EMR_EOF

    body = b"".join(records)
    n_bytes = 108 + len(body)
    emf = header(n_bytes, 1 + len(records), 4) + body
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(emf)
    print(f"wrote {OUT} ({len(emf)} bytes, {1 + len(records)} records)")


if __name__ == "__main__":
    main()
