"""GC-EMF-008 negative EMF+ fixtures: byte surgery on the committed
emfplus_shapes_only.emf / emfplus_classic_rop.emf (repo-relative paths;
GC-EMF-011B CR-024). Usage: make_emfplus_negative.py [outdir]"""
import pathlib
import struct
import sys

BASE = pathlib.Path(__file__).resolve().parent.parent
OUT = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else BASE
OUT.mkdir(parents=True, exist_ok=True)
only = (BASE / "emfplus_shapes_only.emf").read_bytes()
rops_classic = (BASE / "emfplus_classic_rop.emf").read_bytes()


def records(data):
    pos = max(struct.unpack_from("<I", data, 4)[0], 88)
    out = []
    while pos + 8 <= len(data):
        typ, size = struct.unpack_from("<II", data, pos)
        if size < 8 or pos + size > len(data):
            break
        out.append((pos, typ, size))
        if typ == 14:
            break
        pos += size
    return out


def eof_at(data):
    return records(data)[-1][0]


def bitblt_record(rop):
    rec = bytearray(100)
    struct.pack_into("<II", rec, 0, 76, 100)
    struct.pack_into("<iiii", rec, 24, 0, 0, 10, 10)  # xDest,yDest,cx,cy at 24..40
    struct.pack_into("<I", rec, 40, rop)
    return bytes(rec)


def stub_record(data):
    for pos, typ, size in records(data):
        if typ == 76 and struct.unpack_from("<I", data, pos + 40)[0] == 0x00AA0029:
            return data[pos:pos + size]
    raise AssertionError("stub not found")


# 1. Only + a real DSTINVERT BITBLT injected before EOF: unplayed=2, stubs=1.
data = bytearray(only)
at = eof_at(data)
data = data[:at] + bitblt_record(0x00550009) + data[at:]
(OUT / "emfplus_dstinvert_injected.emf").write_bytes(bytes(data))

# 2. Only + a second copy of the genuine stub: unplayed=2, stubs=2.
stub = stub_record(only)
data = bytearray(only)
at = eof_at(data)
data = data[:at] + stub + data[at:]
(OUT / "emfplus_stub_twice.emf").write_bytes(bytes(data))

# 3. Classic file (rops.emf, one genuine DSTINVERT PatBlt) + an injected
#    EMF+ comment carrying only an EmfPlusHeader: has_emfplus true, stubs=0.
header_sub = struct.pack("<HHII", 0x4001, 0, 28, 16) + struct.pack("<IIII", 0x00010000, 96, 0, 0)
# EMR_COMMENT: Type, Size, cbData, Reserved(=the "EMF+" signature), then records.
comment = struct.pack("<III", 70, 16 + len(header_sub), len(header_sub) + 4) + struct.pack("<I", 0x2B464D45) + header_sub
data = bytearray(rops_classic)
at = eof_at(data)
data = data[:at] + comment + data[at:]
(OUT / "emfplus_comment_injected_classic.emf").write_bytes(bytes(data))

# 4. "EMF+" signature bytes sitting across a record boundary: a 12-byte
#    GDICOMMENT record (no room for the identifier inside its own size).
header = bytearray((BASE / "emfplus_shapes_only.emf").read_bytes()[:108])
comment = struct.pack("<IIII", 70, 12, 0, 0)
fake = struct.pack("<I", 0x2B464D45)  # lands at pos+12 of the next record's type field area
eof = struct.pack("<II", 14, 20) + b"\x00" * 12
(OUT / "emfplus_sig_outside.emf").write_bytes(bytes(header) + comment + fake + eof)

# 5. Damaged second GDICOMMENT (the one carrying objects + drawing records):
#    first subrecord size 28 -> 8 breaks the comment loop, so its content is
#    lost while later records still play.
data = bytearray(only)
recs = records(data)
comments = [(pos, size) for pos, typ, size in recs if typ == 70]
pos, size = comments[1]
struct.pack_into("<I", data, pos + 16 + 4, 8)
(OUT / "emfplus_damaged_comment.emf").write_bytes(bytes(data))

for f in sorted(OUT.glob("*.emf")):
    print(f.name, f.stat().st_size)
