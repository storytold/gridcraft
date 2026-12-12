#!/usr/bin/env python3
"""Synthetic EMF for alpha/composition checks (r6). No renderer is changed here.

Built 1:1 with the 640x360 target (rclFrame 16900x9500 at 0.01 mm, szlDevice
640x360, szlMillimeters 169x95), so a 16x16 DIB blits one pixel per pixel.

Tests:
  1 per-pixel alpha 0/128/255/128 (AC_SRC_ALPHA, const 255) over transparent
  2 the same over an opaque orange rectangle
  3 SourceConstantAlpha 128 without AC_SRC_ALPHA, DIB 4th byte 0/128/255/64
  4 constant 128 together with per-pixel alpha
  5 two 50% elements overlapping over an opaque grey rectangle
  6 SRCCOPY 32-bit BI_RGB, 4th byte 0/128/255/64 (must stay opaque)
  7 two 50% elements overlapping over a transparent background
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
LINETO, BEGINPATH, ENDPATH, CLOSEFIGURE, FILLPATH = 54, 59, 60, 61, 62
STRETCHDIBITS, ALPHABLEND = 81, 114

FRAME = (16900, 9500)
DEVICE = (640, 360)
MM = (169, 95)
BOUNDS = (0, 0, 640, 360)

# Four horizontal bands of a 16x16 source: straight colour and alpha.
BANDS = [
    ((200, 40, 40), 0),
    ((40, 160, 40), 128),
    ((40, 40, 200), 255),
    ((220, 180, 40), 128),
]
# 4th byte for DIBs that must not be read as alpha.
ARB_ALPHA = [0, 128, 255, 64]
ORANGE = (255, 140, 0)
GREY = (128, 128, 128)
CONST = 128

CELL = 100
CELLS = {
    "perpx_transparent": (30, 30),
    "perpx_on_bg": (130, 30),
    "const_on_bg": (230, 30),
    "const_perpx_on_bg": (330, 30),
    "overlap_on_bg": (430, 30),
    "srccopy": (530, 30),
    "overlap_transparent": (30, 200),
}
BLIT = 16
OVERLAP_C1 = (200, 40, 40)
OVERLAP_C2 = (40, 40, 200)


def colorref(rgb):
    return rgb[0] | (rgb[1] << 8) | (rgb[2] << 16)


def rec(func, body=b""):
    return struct.pack("<II", func, 8 + len(body)) + body


def select(slot):
    return rec(SELECTOBJECT, struct.pack("<I", slot))


def brush(slot, rgb):
    return rec(CREATEBRUSHINDIRECT, struct.pack("<IIII", slot, 0, colorref(rgb), 0))


def polygon(points):
    out = rec(BEGINPATH) + rec(MOVETOEX, struct.pack("<ii", *points[0]))
    for p in points[1:]:
        out += rec(LINETO, struct.pack("<ii", *p))
    return out + rec(CLOSEFIGURE) + rec(ENDPATH) + rec(FILLPATH, struct.pack("<4i", 0, 0, 0, 0))


def dib32(rows):
    """rows: top-down list of (r,g,b,a) -> BITMAPINFOHEADER + bottom-up BGRA bits."""
    h, w = len(rows), len(rows[0])
    info = struct.pack("<IiiHHIIiiII", 40, w, h, 1, 32, 0, w * h * 4, 0, 0, 0, 0)
    bits = bytearray()
    for row in reversed(rows):
        for r, g, b, a in row:
            bits += bytes((b, g, r, a))
    return info, bytes(bits)


def band_rows(per_pixel: bool):
    """16x16 rows. per_pixel: premultiplied colour + real alpha. Else straight colour
    with the arbitrary 4th byte that a non-AC_SRC_ALPHA source must ignore."""
    rows = []
    for y in range(16):
        band = y // 4
        c, a = BANDS[band]
        if per_pixel:
            px = (round(c[0] * a / 255), round(c[1] * a / 255), round(c[2] * a / 255), a)
        else:
            px = (c[0], c[1], c[2], ARB_ALPHA[band])
        rows.append([px] * 16)
    return rows


def uniform_rows(rgb, a):
    if a == 255:
        px = (rgb[0], rgb[1], rgb[2], 255)
    else:
        px = (round(rgb[0] * a / 255), round(rgb[1] * a / 255), round(rgb[2] * a / 255), a)
    return [[px] * 16 for _ in range(16)]


def blit_record(func, x, y, size, info, bits, constant=0, per_pixel=False):
    w = h = size
    off_bmi = 108 if func == ALPHABLEND else 80
    off_bits = off_bmi + len(info)
    body = struct.pack("<4i", x, y, x + w, y + h)
    if func == ALPHABLEND:
        # xDest,yDest,cxDest,cyDest; BLENDFUNCTION; xSrc,ySrc; xform; bkColor; usage.
        body += struct.pack("<4i", x, y, w, h)
        body += bytes((0, 0, constant, 1 if per_pixel else 0))
        body += struct.pack("<2i", 0, 0)
        body += struct.pack("<6f", 1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
        body += struct.pack("<I", 0)
        body += struct.pack("<I", 0)
    else:
        # xDest,yDest,xSrc,ySrc; cxSrc,cySrc; bmi/bits pairs; usage; rop; cxDest,cyDest.
        body += struct.pack("<4i", x, y, 0, 0)
        body += struct.pack("<2i", w, h)
        body += struct.pack("<4I", off_bmi, len(info), off_bits, len(bits))
        body += struct.pack("<2I", 0, 0x00CC0020)
        body += struct.pack("<2i", w, h)
        return rec(func, body + info + bits)
    body += struct.pack("<4I", off_bmi, len(info), off_bits, len(bits))
    body += struct.pack("<2i", w, h)
    return rec(func, body + info + bits)


def background(x0, y0, x1, y1, slot):
    return select(slot) + select(0x80000008) + polygon([(x0, y0), (x1, y0), (x1, y1), (x0, y1)])


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    records = [
        rec(SETMAPMODE, struct.pack("<I", 1)),
        rec(SETBKMODE, struct.pack("<I", 1)),
        rec(SETPOLYFILLMODE, struct.pack("<I", 2)),
        rec(SETROP2, struct.pack("<I", 13)),
        brush(1, ORANGE),
        brush(2, GREY),
    ]

    # 1: per-pixel alpha over transparent.
    x, y = CELLS["perpx_transparent"]
    records.append(blit_record(ALPHABLEND, x, y, BLIT, *dib32(band_rows(True)), constant=255, per_pixel=True))

    # 2: same over opaque orange.
    x, y = CELLS["perpx_on_bg"]
    records.append(background(x - 12, y - 12, x + BLIT + 12, y + BLIT + 12, 1))
    records.append(blit_record(ALPHABLEND, x, y, BLIT, *dib32(band_rows(True)), constant=255, per_pixel=True))

    # 3: constant alpha only; 4th byte varies and must be ignored.
    x, y = CELLS["const_on_bg"]
    records.append(background(x - 12, y - 12, x + BLIT + 12, y + BLIT + 12, 1))
    records.append(blit_record(ALPHABLEND, x, y, BLIT, *dib32(band_rows(False)), constant=CONST, per_pixel=False))

    # 4: constant and per-pixel together.
    x, y = CELLS["const_perpx_on_bg"]
    records.append(background(x - 12, y - 12, x + BLIT + 12, y + BLIT + 12, 1))
    records.append(blit_record(ALPHABLEND, x, y, BLIT, *dib32(band_rows(True)), constant=CONST, per_pixel=True))

    # 5: two 50% elements overlapping over opaque grey.
    x, y = CELLS["overlap_on_bg"]
    records.append(background(x - 12, y - 12, x + BLIT + 20, y + BLIT + 20, 2))
    records.append(blit_record(ALPHABLEND, x, y, BLIT, *dib32(uniform_rows(OVERLAP_C1, 128)), constant=255, per_pixel=True))
    records.append(blit_record(ALPHABLEND, x + 8, y + 8, BLIT, *dib32(uniform_rows(OVERLAP_C2, 128)), constant=255, per_pixel=True))

    # 6: SRCCOPY 32-bit BI_RGB; the 4th byte is not alpha.
    x, y = CELLS["srccopy"]
    records.append(blit_record(STRETCHDIBITS, x, y, BLIT, *dib32(band_rows(False))))

    # 7: two 50% elements overlapping over transparent.
    x, y = CELLS["overlap_transparent"]
    records.append(blit_record(ALPHABLEND, x, y, BLIT, *dib32(uniform_rows(OVERLAP_C1, 128)), constant=255, per_pixel=True))
    records.append(blit_record(ALPHABLEND, x + 8, y + 8, BLIT, *dib32(uniform_rows(OVERLAP_C2, 128)), constant=255, per_pixel=True))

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
    header += struct.pack("<H", 3) + struct.pack("<H", 0)
    header += struct.pack("<II", 0, 0)
    header += struct.pack("<I", 0)
    header += struct.pack("<2i", *DEVICE)
    header += struct.pack("<2i", *MM)
    path = OUT / "alpha.emf"
    path.write_bytes(header + body)
    print(f"{path} bytes={n_bytes} records={n_records}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
