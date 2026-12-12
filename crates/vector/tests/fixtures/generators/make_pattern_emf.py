#!/usr/bin/env python3
"""Synthetic EMF for pattern-fill checks (r5). No renderer is changed here.

The EMF is built 1:1 with the 640x360 target (rclFrame 16900x9500 at 0.01 mm,
szlDevice 640x360, szlMillimeters 169x95), so one logical unit is one target
pixel at 100% and native GDI's device-space pattern brush shares the scale.

Scene, in target pixels:
  orange underlay rectangle (40,30)-(420,340)
  pattern triangle A (80,50),(400,50),(80,330)
  purple overlay square (140,140)-(200,200)
  circle clip (500,150,r=80) around pattern triangle B (430,50),(620,50),(620,330)

The 16x16 tile is asymmetric: four 8x8 colour quadrants plus magenta (0,0),
cyan (15,0), black (0,15) and brown (15,15) corner pixels.
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent

HEADER, EOF = 1, 14
SETMAPMODE, SETBKMODE, SETPOLYFILLMODE, SETROP2 = 17, 18, 19, 20
MOVETOEX, SELECTOBJECT = 27, 37
CREATEBRUSHINDIRECT, SAVEDC, RESTOREDC = 39, 33, 34
INTERSECTCLIPRECT, ELLIPSE, LINETO = 30, 42, 54
BEGINPATH, ENDPATH, CLOSEFIGURE, FILLPATH, SELECTCLIPPATH = 59, 60, 61, 62, 67
CREATEDIBPATTERNBRUSHPT = 94

SRCCOPY = 0x00CC0020
RGN_AND = 1
FRAME = (16900, 9500)
DEVICE = (640, 360)
MM = (169, 95)
BOUNDS = (0, 0, 640, 360)

TILE_W, TILE_H = 16, 16
TILE_ROWS = []
for y in range(TILE_H):
    row = []
    for x in range(TILE_W):
        if x < 8 and y < 8:
            c = (220, 30, 30)      # TL red
        elif x >= 8 and y < 8:
            c = (30, 180, 30)      # TR green
        elif x < 8:
            c = (30, 30, 220)      # BL blue
        else:
            c = (230, 200, 30)     # BR yellow
        row.append(c)
    TILE_ROWS.append(row)
TILE_ROWS[0][0] = (230, 30, 230)    # magenta
TILE_ROWS[0][15] = (30, 200, 200)   # cyan
TILE_ROWS[15][0] = (0, 0, 0)        # black
TILE_ROWS[15][15] = (120, 60, 0)    # brown

UNDERLAY = (40, 30, 420, 340)
TRI_A = [(80, 50), (400, 50), (80, 330)]
OVERLAY = (140, 140, 200, 200)
CIRCLE = (500, 150, 80)
TRI_B = [(430, 50), (620, 50), (620, 330)]

ORANGE = (255, 140, 0)
PURPLE = (160, 0, 160)


def colorref(rgb):
    return rgb[0] | (rgb[1] << 8) | (rgb[2] << 16)


def rec(func, body=b""):
    return struct.pack("<II", func, 8 + len(body)) + body


def select(slot):
    return rec(SELECTOBJECT, struct.pack("<I", slot))


def brush(slot, rgb):
    return rec(CREATEBRUSHINDIRECT, struct.pack("<IIII", slot, 0, colorref(rgb), 0))


def move(p):
    return rec(MOVETOEX, struct.pack("<ii", *p))


def line(p):
    return rec(LINETO, struct.pack("<ii", *p))


def polygon(points):
    out = rec(BEGINPATH) + move(points[0])
    for p in points[1:]:
        out += line(p)
    return out + rec(CLOSEFIGURE) + rec(ENDPATH) + rec(FILLPATH, struct.pack("<4i", 0, 0, 0, 0))


def tile_header():
    return struct.pack("<IiiHHIIiiII", 40, TILE_W, TILE_H, 1, 32, 0, TILE_W * TILE_H * 4, 0, 0, 0, 0)


def tile_bits():
    out = bytearray()
    for row in reversed(TILE_ROWS):  # bottom-up
        for r, g, b in row:
            out += bytes((b, g, r, 255))
    return bytes(out)


def dib_pattern_brush(slot):
    info, bits = tile_header(), tile_bits()
    off_bmi = 32
    off_bits = off_bmi + len(info)
    body = struct.pack("<II", slot, 0)  # ihBrush, iUsage = DIB_RGB_COLORS
    body += struct.pack("<4I", off_bmi, len(info), off_bits, len(bits))
    return rec(CREATEDIBPATTERNBRUSHPT, body + info + bits)


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    records = [
        rec(SETMAPMODE, struct.pack("<I", 1)),
        rec(SETBKMODE, struct.pack("<I", 1)),
        rec(SETPOLYFILLMODE, struct.pack("<I", 2)),
        rec(SETROP2, struct.pack("<I", 13)),
        dib_pattern_brush(1),
        brush(2, ORANGE),
        brush(3, PURPLE),
        select(0x80000008),  # stock NULL_PEN: no outline, as the proof fills only
        # Orange underlay.
        select(2),
        polygon([(UNDERLAY[0], UNDERLAY[1]), (UNDERLAY[2], UNDERLAY[1]), (UNDERLAY[2], UNDERLAY[3]), (UNDERLAY[0], UNDERLAY[3])]),
        # Pattern triangle A.
        select(1),
        polygon(TRI_A),
        # Purple overlay square, drawn last over A.
        select(3),
        polygon([(OVERLAY[0], OVERLAY[1]), (OVERLAY[2], OVERLAY[1]), (OVERLAY[2], OVERLAY[3]), (OVERLAY[0], OVERLAY[3])]),
        # Clipped pattern triangle B.
        rec(SAVEDC),
        rec(BEGINPATH) + rec(ELLIPSE, struct.pack("<4i", CIRCLE[0] - CIRCLE[2], CIRCLE[1] - CIRCLE[2], CIRCLE[0] + CIRCLE[2], CIRCLE[1] + CIRCLE[2])) + rec(ENDPATH),
        rec(SELECTCLIPPATH, struct.pack("<I", RGN_AND)),
        select(1),
        polygon(TRI_B),
        rec(RESTOREDC, struct.pack("<i", -1)),
    ]
    body = b"".join(records) + rec(EOF, struct.pack("<III", 0, 0, 20))
    n_bytes = 88 + len(body)
    n_records = 1
    pos = 0
    while pos + 8 <= len(body):
        size = struct.unpack_from("<I", body, pos + 4)[0]
        n_records += 1
        pos += size
    header = struct.pack("<II", HEADER, 88)
    header += struct.pack("<4i", *BOUNDS)
    header += struct.pack("<4i", 0, 0, FRAME[0], FRAME[1])
    header += struct.pack("<I", 0x464D4520)
    header += struct.pack("<I", 0x00010000)
    header += struct.pack("<II", n_bytes, n_records)
    header += struct.pack("<H", 4) + struct.pack("<H", 0)  # handles 0..3
    header += struct.pack("<II", 0, 0)
    header += struct.pack("<I", 0)
    header += struct.pack("<2i", *DEVICE)
    header += struct.pack("<2i", *MM)
    path = OUT / "pattern.emf"
    path.write_bytes(header + body)
    print(f"{path} bytes={n_bytes} records={n_records}")
    print(f"place scale: {640.0 / (FRAME[0] * DEVICE[0] / (MM[0] * 100)):.9f} x {360.0 / (FRAME[1] * DEVICE[1] / (MM[1] * 100)):.9f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
