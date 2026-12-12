#!/usr/bin/env python3
"""Synthetic EMF for clipping checks (r4). No renderer is changed here.

Six cells in device space (8030x4534, 0.01 mm units, same frame as vector.emf):

  rect_raster   raster clipped by INTERSECTCLIPRECT (left half)
  rect_vector   filled vector bar clipped by INTERSECTCLIPRECT (left half)
  path_raster   raster clipped by a triangular SELECTCLIPPATH (RGN_AND)
  intersect     raster clipped by a rectangle AND a circular path
  savedc        clipped raster, RESTOREDC, then an unclipped raster
  control       unclipped raster
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent

HEADER, EOF = 1, 14
SETMAPMODE, SETBKMODE, SETPOLYFILLMODE, SETROP2 = 17, 18, 19, 20
MOVETOEX, SETWORLDTRANSFORM, SELECTOBJECT = 27, 35, 37
CREATEBRUSHINDIRECT, SAVEDC, RESTOREDC = 39, 33, 34
INTERSECTCLIPRECT, ELLIPSE, LINETO = 30, 42, 54
BEGINPATH, ENDPATH, CLOSEFIGURE, FILLPATH, SELECTCLIPPATH = 59, 60, 61, 62, 67
STRETCHDIBITS = 81

RGN_AND = 1
SRCCOPY = 0x00CC0020
FRAME = (16999, 9599)
DEVICE = (10205, 13181)
MM = (216, 279)
BOUNDS = (0, 0, 8030, 4534)

CELLS = {
    "rect_raster": (100, 100),
    "rect_vector": (2700, 100),
    "path_raster": (5300, 100),
    "intersect": (100, 2400),
    "savedc": (2700, 2400),
    "control": (5300, 2400),
}
RASTER = (100, 200, 800, 500)
VECTOR = (100, 900, 800, 300)
RECT_RASTER_CLIP = (100, 200, 500, 700)
RECT_VECTOR_CLIP = (100, 900, 500, 1200)
TRIANGLE = [(100, 200), (900, 200), (100, 700)]
CIRCLE = (500, 350, 250)  # cx, cy, r
TOP_RECT = (100, 200, 900, 500)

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
ORANGE = (255, 140, 0)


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


def rect_record(func, rect):
    return rec(func, struct.pack("<4i", *rect))


def polygon(points, brush_slot):
    out = select(brush_slot) + select(0x80000008) + rec(BEGINPATH) + move(points[0])
    for p in points[1:]:
        out += line(p)
    return out + rec(CLOSEFIGURE) + rec(ENDPATH) + rec(FILLPATH, struct.pack("<4i", 0, 0, 0, 0))


def path_clip(builder, mode=RGN_AND):
    return rec(BEGINPATH) + builder + rec(ENDPATH) + rec(SELECTCLIPPATH, struct.pack("<I", mode))


def dib_header():
    return struct.pack("<IiiHHIIiiII", 40, RASTER_W, RASTER_H, 1, 32, 0, RASTER_W * RASTER_H * 4, 0, 0, 0, 0)


def dib_bits():
    out = bytearray()
    for row in reversed(ROWS):
        for key in row:
            r, g, b = COLORS[key]
            out += bytes((b, g, r, 255))
    return bytes(out)


def stretch_dibits(origin):
    x, y = origin
    w, h = RASTER[2], RASTER[3]
    info, bits = dib_header(), dib_bits()
    body = struct.pack("<4i", x, y, x + w, y + h)
    body += struct.pack("<4i", x, y, 0, 0)
    body += struct.pack("<2i", RASTER_W, RASTER_H)
    body += struct.pack("<4I", 80, len(info), 80 + len(info), len(bits))
    body += struct.pack("<II", 0, SRCCOPY)
    body += struct.pack("<2i", w, h)
    return rec(STRETCHDIBITS, body + info + bits)


def cell_records(name):
    cx, cy = CELLS[name]

    def at(p):
        return (p[0] + cx, p[1] + cy)

    def r_at(rect):
        return (rect[0] + cx, rect[1] + cy, rect[2] + cx, rect[3] + cy)

    out = [rec(SAVEDC)]
    if name == "rect_raster":
        out.append(rect_record(INTERSECTCLIPRECT, r_at(RECT_RASTER_CLIP)))
        out.append(stretch_dibits(at(RASTER[:2])))
    elif name == "rect_vector":
        out.append(rect_record(INTERSECTCLIPRECT, r_at(RECT_VECTOR_CLIP)))
        vx, vy, vw, vh = VECTOR
        out.append(polygon([at((vx, vy)), at((vx + vw, vy)), at((vx + vw, vy + vh)), at((vx, vy + vh))], 1))
    elif name == "path_raster":
        out.append(path_clip(b"".join([move(at(TRIANGLE[0])), line(at(TRIANGLE[1])), line(at(TRIANGLE[2])), rec(CLOSEFIGURE)])))
        out.append(stretch_dibits(at(RASTER[:2])))
    elif name == "intersect":
        out.append(rect_record(INTERSECTCLIPRECT, r_at(TOP_RECT)))
        cx0, cy0, rr = CIRCLE
        out.append(path_clip(rect_record(ELLIPSE, (cx0 - rr + cx, cy0 - rr + cy, cx0 + rr + cx, cy0 + rr + cy))))
        out.append(stretch_dibits(at(RASTER[:2])))
    elif name == "savedc":
        out.append(rect_record(INTERSECTCLIPRECT, r_at(RECT_RASTER_CLIP)))
        out.append(stretch_dibits(at(RASTER[:2])))
        out.append(rec(RESTOREDC, struct.pack("<i", -1)))
        # No SAVEDC around the second raster: the restored clip must not apply.
        out.append(stretch_dibits(at((RASTER[0], 900))))
        return out
    elif name == "control":
        out.append(stretch_dibits(at(RASTER[:2])))
    out.append(rec(RESTOREDC, struct.pack("<i", -1)))
    return out


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    records = [
        rec(SETMAPMODE, struct.pack("<I", 1)),
        rec(SETBKMODE, struct.pack("<I", 1)),
        rec(SETPOLYFILLMODE, struct.pack("<I", 2)),
        rec(SETROP2, struct.pack("<I", 13)),
        brush(1, ORANGE),
    ]
    for name in CELLS:
        records += cell_records(name)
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
    header += struct.pack("<H", 2) + struct.pack("<H", 0)  # handles 0..1, handle 1 used
    header += struct.pack("<II", 0, 0)
    header += struct.pack("<I", 0)
    header += struct.pack("<2i", *DEVICE)
    header += struct.pack("<2i", *MM)
    path = OUT / "clips.emf"
    path.write_bytes(header + body)
    print(f"{path} bytes={n_bytes} records={n_records}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
