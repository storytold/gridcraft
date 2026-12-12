"""GC-EMF-008-R1 F008: additional negative EMF+ fixtures (byte surgery on the
generated GDI+ fixtures; same provenance style as 008/make_negative.py)."""
import pathlib, struct, hashlib

BASE = pathlib.Path(__file__).resolve().parent.parent
import sys
OUTS = [pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else BASE]
for o in OUTS: o.mkdir(parents=True, exist_ok=True)
only = (BASE / "emfplus_shapes_only.emf").read_bytes()
dual = (BASE / "emfplus_shapes_dual.emf").read_bytes()
rops = (BASE / "emfplus_classic_rop.emf").read_bytes()

def records(data):
    pos = max(struct.unpack_from("<I", data, 4)[0], 88)
    out = []
    while pos + 8 <= len(data):
        typ, size = struct.unpack_from("<II", data, pos)
        if size < 8 or pos + size > len(data): break
        out.append((pos, typ, size))
        if typ == 14: break
        pos += size
    return out

def bitblt(rop, size=100):
    rec = bytearray(size)
    struct.pack_into("<II", rec, 0, 76, size)
    struct.pack_into("<iiii", rec, 24, 0, 0, 10, 10)
    if size >= 44: struct.pack_into("<I", rec, 40, rop)
    return bytes(rec)

def emit(name, data):
    for o in OUTS: (o / name).write_bytes(data)
    print(name, len(data), hashlib.sha256(data).hexdigest())

recs = records(only)
first_comment = next(p for p,t,s in recs if t==70)

# 1. cbData below the identifier size (2 < 4): not a valid EMF+ comment.
d = bytearray(only); struct.pack_into("<I", d, first_comment+8, 2)
emit("emfplus_cbdata_below_signature.emf", bytes(d))

# 2. cbData far beyond the record (checked arithmetic on 32-bit too).
d = bytearray(only); struct.pack_into("<I", d, first_comment+8, 0xFFFFFFF0)
emit("emfplus_cbdata_beyond_record.emf", bytes(d))

# 2b. cbData shorter than the record with nonzero trailing bytes.
d = bytearray(only); struct.pack_into("<I", d, first_comment+8, 28)
emit("emfplus_cbdata_padding.emf", bytes(d))

# 3. Dual file: GetDC window in a late EMF+ comment, then a genuine DSTINVERT
#    the parser plays (unplayed=1). The trailing stub sits in the skipped
#    classic fallback and must not account for it.
drecs = records(dual)
final_comment = [p for p,t,s in drecs if t==70][-1]
getdc = struct.pack("<HHII", 0x4004, 0, 12, 0)  # EmfPlusGetDC, no data
comment = struct.pack("<III", 70, 16+len(getdc), 4+len(getdc)) + struct.pack("<I", 0x2B464D45) + getdc
data = dual[:final_comment] + comment + bitblt(0x00550009) + dual[final_comment:]
emit("emfplus_dual_getdc_dstinvert.emf", data)

# 4. Only file whose stub BITBLT is truncated to 40 bytes (no ROP field),
#    plus a genuine DSTINVERT: unplayed=1, proven stubs=0.
stub_pos = next(p for p,t,s in recs if t==76)
short = bytearray(only[stub_pos:stub_pos+100]); short = short[:40]
struct.pack_into("<I", short, 4, 40)
data = bytearray(only[:stub_pos] + bytes(short) + only[stub_pos+100:])
eof = records(bytes(data))[-1][0]
data = data[:eof] + bytearray(bitblt(0x00550009)) + data[eof:]
emit("emfplus_short_bitblt_plus_dstinvert.emf", bytes(data))

# 5. Extreme stub record size (0xFFFFFFF0): parser stops there; the walk is
#    unsound even though every counter reads zero.
d = bytearray(only); struct.pack_into("<I", d, stub_pos+4, 0xFFFFFFF0)
emit("emfplus_stub_huge_size.emf", bytes(d))

# 6. Sole EMF+ comment with cbData below the signature, in a classic file:
#    has_emfplus must stay false.
header_sub = struct.pack("<HHII", 0x4001, 0, 28, 16) + struct.pack("<IIII", 0x00010000, 96, 0, 0)
comment = struct.pack("<III", 70, 16+len(header_sub), 2) + struct.pack("<I", 0x2B464D45) + header_sub
rrecs = records(rops); eof = rrecs[-1][0]
emit("emfplus_false_comment_cbdata.emf", rops[:eof] + comment + rops[eof:])
