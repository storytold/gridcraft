#!/usr/bin/env python3
"""Minimal negative fixtures (r7): unsupported SELECTCLIPPATH mode and native text.

Both are well-formed EMFs; the point is the parser diagnostic / item type and the
proof's controlled refusal, not a picture.
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent

HEADER, EOF = 1, 14
SETMAPMODE, SETBKMODE, SETPOLYFILLMODE, SETROP2 = 17, 18, 19, 20
MOVETOEX, SELECTOBJECT = 27, 37
CREATEBRUSHINDIRECT = 39
INTERSECTCLIPRECT, LINETO = 30, 54
BEGINPATH, ENDPATH, CLOSEFIGURE, FILLPATH, SELECTCLIPPATH = 59, 60, 61, 62, 67
EXTTEXTOUTW = 84

FRAME = (16900, 9500)
DEVICE = (640, 360)
MM = (169, 95)
BOUNDS = (0, 0, 640, 360)


def rec(func, body=b""):
    return struct.pack("<II", func, 8 + len(body)) + body


def polygon(points):
    out = rec(BEGINPATH) + rec(MOVETOEX, struct.pack("<ii", *points[0]))
    for p in points[1:]:
        out += rec(LINETO, struct.pack("<ii", *p))
    return out + rec(CLOSEFIGURE) + rec(ENDPATH) + rec(FILLPATH, struct.pack("<4i", 0, 0, 0, 0))


def clip_path_or():
    tri = [(100, 100), (300, 100), (100, 300)]
    out = rec(BEGINPATH) + rec(MOVETOEX, struct.pack("<ii", *tri[0]))
    for p in tri[1:]:
        out += rec(LINETO, struct.pack("<ii", *p))
    out += rec(CLOSEFIGURE) + rec(ENDPATH)
    return out + rec(SELECTCLIPPATH, struct.pack("<I", 2))  # RGN_OR: not representable


def text_record():
    text = "TEST".encode("utf-16-le")
    n = 4
    fixed = 76
    off_string = fixed
    off_dx = off_string + len(text)
    body = struct.pack("<4i", 0, 0, 100, 20)          # rclBounds
    body += struct.pack("<I", 1)                       # iGraphicsMode = GM_COMPATIBLE
    body += struct.pack("<2f", 1.0, 1.0)               # exScale, eyScale
    body += struct.pack("<2i", 10, 10)                 # ptlReference
    body += struct.pack("<I", n)                       # nChars
    body += struct.pack("<I", off_string)              # offString
    body += struct.pack("<I", 0)                       # fOptions
    body += struct.pack("<4i", 0, 0, 100, 20)          # rcl
    body += struct.pack("<I", off_dx)                  # offDx
    body += text
    body += struct.pack("<4i", 0, 0, 0, 0)             # dx advances
    return rec(EXTTEXTOUTW, body)


def assemble(records):
    body = b"".join(records) + rec(EOF, struct.pack("<III", 0, 0, 20))
    n_bytes = 88 + len(body)
    n_records = 1
    pos = 0
    while pos + 8 <= len(body):
        n_records += 1
        pos += struct.unpack_from("<I", body, pos + 4)[0]
    header = struct.pack("<II", HEADER, 88)
    header += struct.pack("<4i", *BOUNDS)
    header += struct.pack("<4i", 0, 0, FRAME[0], FRAME[1])
    header += struct.pack("<I", 0x464D4520)
    header += struct.pack("<I", 0x00010000)
    header += struct.pack("<II", n_bytes, n_records)
    header += struct.pack("<H", 2) + struct.pack("<H", 0)
    header += struct.pack("<II", 0, 0)
    header += struct.pack("<I", 0)
    header += struct.pack("<2i", *DEVICE)
    header += struct.pack("<2i", *MM)
    return header + body


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    setup = [
        rec(SETMAPMODE, struct.pack("<I", 1)),
        rec(SETBKMODE, struct.pack("<I", 1)),
        rec(SETPOLYFILLMODE, struct.pack("<I", 2)),
        rec(SETROP2, struct.pack("<I", 13)),
        rec(CREATEBRUSHINDIRECT, struct.pack("<IIII", 1, 0, 0x00FF0000, 0)),
        rec(SELECTOBJECT, struct.pack("<I", 1)),
    ]
    clip = setup + [rec(INTERSECTCLIPRECT, struct.pack("<4i", 50, 50, 350, 350)), clip_path_or(),
                    polygon([(80, 80), (320, 80), (320, 320), (80, 320)])]
    text = setup + [text_record()]
    for name, records in (("neg_clippath_or.emf", clip), ("neg_text.emf", text)):
        path = OUT / name
        path.write_bytes(assemble(records))
        print(f"{path} bytes={path.stat().st_size}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
