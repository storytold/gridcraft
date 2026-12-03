"""Verify the document printed by Windows, including rendered text."""
import pathlib
import re
import subprocess
import sys

root = pathlib.Path(sys.argv[1])
markers = {"AUTUMN LANTERN", "WINTER ANCHOR", "EXCLUDED ORCHARD"}
for case, width, height, expected in (
    ("a4", 595.28, 841.89, "AUTUMN LANTERN"),
    ("legal", 612, 1008, "WINTER ANCHOR"),
):
    pdf = root / f"{case}.pdf"
    info = subprocess.check_output(["pdfinfo", str(pdf)], text=True)
    assert re.search(r"^Pages:\s+1$", info, re.M), info
    size = re.search(r"^Page size:\s+([0-9.]+) x ([0-9.]+) pts", info, re.M)
    assert size, info
    actual_width, actual_height = map(float, size.groups())
    assert abs(actual_width - width) < 1 and abs(actual_height - height) < 1, info
    text_layer = subprocess.check_output(["pdftotext", "-layout", str(pdf), "-"], text=True)
    assert " ".join(text_layer.split()) == expected, (case, text_layer)
    prefix = root / case
    subprocess.run(["pdftoppm", "-r", "300", "-gray", "-singlefile", "-png", str(pdf), str(prefix)], check=True)
    text = subprocess.check_output(["tesseract", f"{prefix}.png", "stdout", "--psm", "6"], text=True)
    (root / f"{case}.ocr.txt").write_text(text, encoding="utf-8")
    recognized = " ".join(text.upper().split())
    assert expected in recognized, (case, text)
    assert not any(other in recognized for other in markers - {expected}), (case, text)
    print(f"{case}: one {actual_width:g} x {actual_height:g} pt sheet with {expected!r} and no other marker")
