#!/usr/bin/env python3
"""Build a compact synthetic EMF for transform checks (no renderer changes).

One 600x300 asymmetric colour raster plus vector markers (an L, a square and a
dashed line) is drawn five times, each under one world transform:

  A translate (300,300)
  B uniform scale 2 around (2100,300)
  C non-uniform scale (2,0.5) around (3900,300)
  D rotate 90 degrees around (5700,300)
  E mirror in x around (1000,2400)

The EMF device space is 8030x4534 at 0.01 mm per unit (frame 16999x9599),
the same reference geometry as the original vector.emf.
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent

# EMF record types
HEADER, EOF = 1, 14
SETMAPMODE, SETBKMODE, SETPOLYFILLMODE, SETROP2, SETSTRETCHBLTMODE = 17, 18, 19, 20, 21
MOVETOEX, SETWORLDTRANSFORM, SELECTOBJECT = 27, 35, 37
CREATEBRUSHINDIRECT, SAVEDC, RESTOREDC = 39, 33, 34
SETMITERLIMIT, LINETO = 58, 54
BEGINPATH, ENDPATH, CLOSEFIGURE, FILLPATH, STROKEPATH = 59, 60, 61, 62, 64
STRETCHDIBITS, EXTCREATEPEN = 81, 95

SRCCOPY = 0x00CC0020
PS_GEOMETRIC, PS_USERSTYLE = 0x00010000, 7
PS_ENDCAP_FLAT, PS_JOIN_MITER = 0x200, 0x2000

# Device-space frame of the reference geometry (0.01 mm units).
FRAME = (16999, 9599)
DEVICE = (10205, 13181)
MM = (216, 279)
BOUNDS = (0, 0, 8030, 4534)

TRANSFORMS = {
    # name: (m11, m12, m21, m22, dx, dy) in EMF row-vector order
    "A_translate": (1.0, 0.0, 0.0, 1.0, 300.0, 300.0),
    "B_scale2": (2.0, 0.0, 0.0, 2.0, 2100.0, 300.0),
    "C_scale_nonuniform": (2.0, 0.0, 0.0, 0.5, 3900.0, 300.0),
    "D_rotate90": (0.0, 1.0, -1.0, 0.0, 5700.0, 300.0),
    "E_mirror_x": (-1.0, 0.0, 0.0, 1.0, 1000.0, 2400.0),
}

# Raster: 8x4 pixels, 32 bpp BI_RGB, stored bottom-up.
ROWS = [
    ["M", "R", "R", "R", "G", "G", "G", "G"],
    ["R", "R", "R", "R", "G", "G", "G", "G"],
    ["B", "B", "B", "B", "Y", "Y", "Y", "Y"],
    ["B", "B", "B", "B", "Y", "Y", "Y", "K"],
]
COLORS = {
    "M": (230, 30, 230), "R": (220, 30, 30), "G": (30, 180, 30),
    "B": (30, 30, 220), "Y": (230, 200, 30), "K": (0, 0, 0),
}

RASTER_W, RASTER_H = 8, 4
RASTER_DEST = (0, 0, 600, 300)  # local logical rectangle


def colorref(rgb: tuple[int, int, int]) -> int:
    return rgb[0] | (rgb[1] << 8) | (rgb[2] << 16)


def rec(func: int, body: bytes = b"") -> bytes:
    return struct.pack("<II", func, 8 + len(body)) + body


def world(xf) -> bytes:
    return rec(SETWORLDTRANSFORM, struct.pack("<6f", *xf))


def select(slot: int) -> bytes:
    return rec(SELECTOBJECT, struct.pack("<I", slot))


def brush(slot: int, rgb) -> bytes:
    return rec(CREATEBRUSHINDIRECT, struct.pack("<IIII", slot, 0, colorref(rgb), 0))


def ext_pen(slot: int, width: int, rgb, entries: list[int]) -> bytes:
    style = PS_GEOMETRIC | PS_USERSTYLE | PS_ENDCAP_FLAT | PS_JOIN_MITER
    n = len(entries)
    body = struct.pack("<IIIII", slot, 0, 0, 0, 0)
    body += struct.pack("<IIIIII", style, width, 0, colorref(rgb), 0, n)
    body += b"".join(struct.pack("<I", e) for e in entries)
    return rec(EXTCREATEPEN, body)


def fill_polygon(points: list[tuple[int, int]], brush_slot: int) -> bytes:
    out = select(brush_slot) + rec(BEGINPATH)
    out += rec(MOVETOEX, struct.pack("<ii", *points[0]))
    for p in points[1:]:
        out += rec(LINETO, struct.pack("<ii", *p))
    out += rec(CLOSEFIGURE) + rec(ENDPATH) + rec(FILLPATH, struct.pack("<4i", 0, 0, 0, 0))
    return out


def stroke_line(a: tuple[int, int], b: tuple[int, int], pen_slot: int) -> bytes:
    out = select(pen_slot) + rec(BEGINPATH)
    out += rec(MOVETOEX, struct.pack("<ii", *a))
    out += rec(LINETO, struct.pack("<ii", *b))
    out += rec(ENDPATH) + rec(STROKEPATH, struct.pack("<4i", 0, 0, 0, 0))
    return out


def dib_header() -> bytes:
    return struct.pack("<IiiHHIIiiII", 40, RASTER_W, RASTER_H, 1, 32, 0, RASTER_W * RASTER_H * 4, 0, 0, 0, 0)


def dib_bits() -> bytes:
    out = bytearray()
    for row in reversed(ROWS):  # bottom-up
        for key in row:
            r, g, b = COLORS[key]
            out += bytes((b, g, r, 255))
    return bytes(out)


def stretch_dibits(xf) -> bytes:
    x, y, w, h = RASTER_DEST
    m11, m12, m21, m22, dx, dy = xf
    corners = [
        (x * m11 + y * m21 + dx, x * m12 + y * m22 + dy),
        ((x + w) * m11 + y * m21 + dx, (x + w) * m12 + y * m22 + dy),
        (x * m11 + (y + h) * m21 + dx, x * m12 + (y + h) * m22 + dy),
        ((x + w) * m11 + (y + h) * m21 + dx, (x + w) * m12 + (y + h) * m22 + dy),
    ]
    xs = [c[0] for c in corners]
    ys = [c[1] for c in corners]
    bounds = (int(min(xs)), int(min(ys)), int(max(xs) + 0.999), int(max(ys) + 0.999))
    info, bits = dib_header(), dib_bits()
    body = struct.pack("<4i", *bounds)
    body += struct.pack("<4i", x, y, 0, 0)
    body += struct.pack("<2i", RASTER_W, RASTER_H)
    body += struct.pack("<4I", 80, len(info), 80 + len(info), len(bits))
    body += struct.pack("<II", 0, SRCCOPY)
    body += struct.pack("<2i", w, h)
    return rec(STRETCHDIBITS, body + info + bits)


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    records: list[bytes] = []
    records.append(rec(SETMAPMODE, struct.pack("<I", 1)))          # MM_TEXT
    records.append(rec(SETBKMODE, struct.pack("<I", 1)))          # TRANSPARENT
    records.append(rec(SETPOLYFILLMODE, struct.pack("<I", 2)))    # WINDING
    records.append(rec(SETROP2, struct.pack("<I", 13)))           # R2_COPYPEN
    records.append(rec(SETSTRETCHBLTMODE, struct.pack("<I", 3)))  # COLORONCOLOR
    records.append(brush(1, (255, 140, 0)))                        # L: orange
    records.append(brush(2, (160, 0, 160)))                        # square: purple
    records.append(ext_pen(3, 8, (0, 100, 0), [12, 6]))            # dashed line
    records.append(rec(SETMITERLIMIT, struct.pack("<I", 10)))

    # Opaque white background over the whole frame.
    records.append(select(0x80000000))
    records.append(rec(BEGINPATH))
    records.append(rec(MOVETOEX, struct.pack("<ii", 0, 0)))
    records.append(rec(LINETO, struct.pack("<ii", BOUNDS[2], 0)))
    records.append(rec(LINETO, struct.pack("<ii", BOUNDS[2], BOUNDS[3])))
    records.append(rec(LINETO, struct.pack("<ii", 0, BOUNDS[3])))
    records.append(rec(CLOSEFIGURE) + rec(ENDPATH) + rec(FILLPATH, struct.pack("<4i", 0, 0, 0, 0)))

    l_shape = [(620, 0), (720, 0), (720, 60), (680, 60), (680, 140), (620, 140)]
    square = [(620, 180), (720, 180), (720, 280), (620, 280)]

    for name, xf in TRANSFORMS.items():
        records.append(rec(SAVEDC))
        records.append(world(xf))
        records.append(stretch_dibits(xf))
        records.append(fill_polygon(l_shape, 1))
        records.append(fill_polygon(square, 2))
        records.append(stroke_line((620, 290), (720, 290), 3))
        records.append(rec(RESTOREDC, struct.pack("<i", -1)))

    eof = rec(EOF, struct.pack("<III", 0, 0, 20))
    records.append(eof)

    body = b"".join(records)
    n_bytes = 88 + len(body)
    # Count real EMF records in the body (a helper appends several at once).
    n_records = 1
    pos = 0
    while pos + 8 <= len(body):
        size = struct.unpack_from("<I", body, pos + 4)[0]
        if size < 8 or pos + size > len(body):
            raise SystemExit(f"bad record at {pos}")
        n_records += 1
        pos += size
    if pos != len(body):
        raise SystemExit(f"record scan ended at {pos}, body is {len(body)}")
    header = struct.pack("<II", HEADER, 88)
    header += struct.pack("<4i", *BOUNDS)
    header += struct.pack("<4i", 0, 0, FRAME[0], FRAME[1])
    header += struct.pack("<I", 0x464D4520)  # " EMF"
    header += struct.pack("<I", 0x00010000)
    header += struct.pack("<II", n_bytes, n_records)
    header += struct.pack("<H", 4)  # nHandles: table slots 0..3, handles 1..3 used
    header += struct.pack("<H", 0)  # sReserved
    header += struct.pack("<II", 0, 0)  # nDescription, offDescription
    header += struct.pack("<I", 0)  # nPalEntries
    header += struct.pack("<2i", *DEVICE)
    header += struct.pack("<2i", *MM)
    assert len(header) == 88, len(header)

    path = OUT / "transforms.emf"
    path.write_bytes(header + body)
    print(f"{path} bytes={n_bytes} records={n_records}")
    for name, xf in TRANSFORMS.items():
        print(f"  {name}: {xf}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
