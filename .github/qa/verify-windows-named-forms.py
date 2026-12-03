"""Compare registered forms, raw driver capabilities, validated ticket IDs, and captured sheets."""
import json
import pathlib
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

root = pathlib.Path(sys.argv[1])
diagnose_orientation = "--diagnose-driver-orientation" in sys.argv[2:]
registration = json.loads((root / "registration.json").read_text(encoding="utf-8-sig"))
names = registration["Names"]
capabilities = root / "capabilities.xml"
ns = dict(value for _, value in ET.iterparse(capabilities, events=("start-ns",)))
xml = ET.parse(capabilities)
media = next(feature for feature in xml.findall("psf:Feature", ns) if feature.get("name") == "psk:PageMediaSize")
driver_forms = {}
for option in media.findall("psf:Option", ns):
    label = option.findtext("psf:Property[@name='psk:DisplayName']/psf:Value", namespaces=ns)
    if label in names:
        width = option.findtext("psf:ScoredProperty[@name='psk:MediaSizeWidth']/psf:Value", namespaces=ns)
        height = option.findtext("psf:ScoredProperty[@name='psk:MediaSizeHeight']/psf:Value", namespaces=ns)
        assert (int(width), int(height)) == (registration["Width"], registration["Height"])
        prefix, name = option.attrib["name"].split(":", 1)
        namespace = ns[prefix]
        driver_forms[label] = f"{len(namespace.encode())}:{namespace}{name}"
assert len(set(driver_forms.values())) == 2, driver_forms

log = (root / "gridcraft.log").read_text(encoding="utf-8-sig")
validated = re.findall(r"^CRAFT_QA_VALIDATED_FORM (.*)$", log, re.M)
assert validated == [driver_forms[name] for name in names], validated
for case, label, expected in zip(("left", "right"), names, ("AUTUMN LANTERN", "WINTER ANCHOR"), strict=True):
    receipt, = re.findall(rf"^WINDOWS_GRIDCRAFT_RECEIPT {case} ({{.*}}) spooled 1 sheet\(s\)$", log, re.M)
    paper = json.loads(receipt)
    assert paper["name"] == label and paper["id"] == "form:" + driver_forms[label], paper
    ps = root / f"{case}.ps"
    raw = ps.read_bytes()
    assert raw.startswith(b"%!PS-Adobe-") and b"%%EOF" in raw[-100:], raw[:80]
    assert len(re.findall(rb"^%%Page:", raw, re.M)) == 1, case
    pdf = root / f"{case}.pdf"
    subprocess.run(["gs", "-q", "-dSAFER", "-dNOPAUSE", "-dBATCH", "-sDEVICE=pdfwrite", f"-sOutputFile={pdf}", str(ps)], check=True)
    info = subprocess.check_output(["pdfinfo", str(pdf)], text=True)
    assert re.search(r"^Pages:\s+1$", info, re.M), info
    size = re.search(r"^Page size:\s+([0-9.]+) x ([0-9.]+) pts", info, re.M)
    assert size, info
    actual_width, actual_height = map(float, size.groups())
    expected_width, expected_height = paper["width"], paper["height"]
    if diagnose_orientation:
        # Keep the original assertion for acceptance runs. This mode records a contradictory
        # PScript custom-page request and checks the content independently of its rotation.
        assert b"%%Orientation: Portrait" in raw
        bounds = re.search(rb"^%%PageBoundingBox: 0 0 (\d+) (\d+)", raw, re.M)
        assert bounds, case
        bounds_width, bounds_height = map(int, bounds.groups())
        assert abs(bounds_width - expected_width) < 1 and abs(bounds_height - expected_height) < 1, case
        physical = re.search(rb"(?m)^(\d+) (\d+) 0 0 0 exch pop statusdict /setpageparams get exec", raw)
        assert physical, case
        assert list(map(int, physical.groups())) == [bounds_height, bounds_width]
        assert abs(actual_width - expected_height) < 1 and abs(actual_height - expected_width) < 1, info
        content = subprocess.check_output(["pdftotext", "-raw", str(pdf), "-"], text=True)
        assert "".join(content.split()) == expected.replace(" ", ""), (case, content)
        print(f"{label}: validated {driver_forms[label]}, DSC requests portrait {bounds_width} x {bounds_height} pt, but emitted page setup reverses the dimensions")
    else:
        assert abs(actual_width - expected_width) < 1 and abs(actual_height - expected_height) < 1, info
    prefix = root / case
    subprocess.run(["pdftoppm", "-r", "300", "-gray", "-singlefile", "-png", str(pdf), str(prefix)], check=True)
    render = f"{prefix}.png"
    if diagnose_orientation:
        from PIL import Image
        orientated = f"{prefix}.rotated-for-diagnostic.png"
        with Image.open(render) as image:
            image.transpose(Image.Transpose.ROTATE_270).save(orientated)
        render = orientated
    text = subprocess.check_output(["tesseract", render, "stdout", "--psm", "6"], text=True)
    (root / f"{case}.ocr.txt").write_text(text, encoding="utf-8")
    assert " ".join(text.upper().split()) == expected, (case, text)
    print(f"{label}: {driver_forms[label]}, one {actual_width:g} x {actual_height:g} pt sheet with {expected!r}")
