"""Generate two original Letter pages with distinct text and a 256 ppi image."""
import pathlib
import sys
import zlib

def stream(dictionary, contents):
    return b"<< " + dictionary + f" /Length {len(contents)} >>\nstream\n".encode() + contents + b"\nendstream"

bitmap = bytes(255 if (x // 3 + y // 3) % 2 else 0 for y in range(256) for x in range(256))
objects = [
    b"<< /Type /Catalog /Pages 2 0 R >>",
    b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources 5 0 R /Contents 6 0 R >>",
    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources 5 0 R /Contents 7 0 R >>",
    b"<< /Font << /F1 8 0 R >> /XObject << /ResolutionSwatch 9 0 R >> >>",
    stream(b"", b"BT /F1 18 Tf 42 710 Td (WINPRINT FIRST SHEET) Tj ET q 72 0 0 72 42 600 cm /ResolutionSwatch Do Q"),
    stream(b"", b"BT /F1 18 Tf 42 710 Td (WINPRINT SECOND SHEET) Tj ET"),
    b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    stream(b"/Type /XObject /Subtype /Image /Width 256 /Height 256 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode", zlib.compress(bitmap)),
]
pdf = bytearray(b"%PDF-1.4\n%\xd0\xd1\xd2\xd3\n")
offsets = [0]
for number, value in enumerate(objects, 1):
    offsets.append(len(pdf))
    pdf.extend(f"{number} 0 obj\n".encode() + value + b"\nendobj\n")
xref = len(pdf)
pdf.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
pdf.extend(b"".join(f"{offset:010d} 00000 n \n".encode() for offset in offsets[1:]))
pdf.extend(f"trailer << /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
pathlib.Path(sys.argv[1]).write_bytes(pdf)
