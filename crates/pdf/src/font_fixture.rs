//! Original minimal TrueType test face. All supported characters share one triangle.
pub fn font_bytes(family: &str, bold: bool, italic: bool, full: bool) -> Vec<u8> {
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    let mut hhea = vec![0; 36];
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&2u16.to_be_bytes());
    let maxp = vec![0, 0, 0x50, 0, 0, 2];
    let mut cmap = vec![0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12];
    cmap.extend_from_slice(&[0, 12, 0, 0]);
    let mut codes = vec![32, 160, 0x1f600];
    if full {
        codes.extend(33..=126);
        codes.extend([0xc2, 0xce, 0xe2, 0xee, 0x102, 0x103, 0x218, 0x219, 0x21a, 0x21b]);
        codes.sort_unstable();
    }
    let count = codes.len() as u32;
    for n in [16 + 12 * count, 0, count].into_iter().chain(codes.into_iter().flat_map(|c| [c, c, 1])) {
        cmap.extend_from_slice(&n.to_be_bytes());
    }
    let mut os2 = vec![0; 78];
    os2[63] = u8::from(italic) | (u8::from(bold) << 5);
    let style = match (bold, italic) {
        (false, false) => "Regular",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (true, true) => "BoldItalic",
    };
    let mut name = vec![0, 0, 0, 2, 0, 30];
    let mut strings = Vec::new();
    let ps = format!("{family}-{style}");
    for (id, value) in [(1, family), (6, ps.as_str())] {
        let start = strings.len();
        strings.extend(value.encode_utf16().flat_map(u16::to_be_bytes));
        for n in [3u16, 1, 0x409, id, (strings.len() - start) as u16, start as u16] {
            name.extend(n.to_be_bytes());
        }
    }
    name.extend(strings);
    // A single contour with vertices (0,0), (200,200), (400,0).
    let glyf = vec![0, 1, 0, 0, 0, 0, 1, 144, 0, 200, 0, 2, 0, 0, 49, 55, 23, 200, 200, 200, 200, 0];
    let tables = [
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", vec![0, 0, 0, 0, 1, 244, 0, 0]),
        (b"loca", vec![0, 0, 0, 0, 0, 11]),
        (b"maxp", maxp),
        (b"name", name),
    ];
    let mut bytes = vec![0; 12 + tables.len() * 16];
    bytes[..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    bytes[4..6].copy_from_slice(&(tables.len() as u16).to_be_bytes());
    for (i, (tag, data)) in tables.into_iter().enumerate() {
        let start = 12 + i * 16;
        bytes[start..start + 4].copy_from_slice(tag);
        let offset = bytes.len() as u32;
        bytes[start + 8..start + 12].copy_from_slice(&offset.to_be_bytes());
        bytes[start + 12..start + 16].copy_from_slice(&(data.len() as u32).to_be_bytes());
        bytes.extend(data);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
    }
    bytes
}

/// Run in a fresh process so the process-wide font caches cannot leak between tests.
#[cfg(not(target_arch = "wasm32"))]
pub fn with_fonts(check: impl FnOnce()) {
    use std::{env, fs, process};
    let thread = std::thread::current();
    let test = thread.name().unwrap();
    const MARKER: &str = "GRIDCRAFT_FONT_FIXTURE_TEST";
    if env::var(MARKER).as_deref() == Ok(test) {
        check();
        return;
    }
    let root = env::temp_dir().join(format!("gridcraft-{}-{:?}", process::id(), thread.id()));
    fs::create_dir(&root).unwrap();
    let dir = root.join("nested");
    fs::create_dir(&dir).unwrap();
    for (i, file) in ["arial.ttf", "arialbd.ttf", "ariali.ttf", "arialbi.ttf"].iter().enumerate() {
        fs::write(dir.join(file), font_bytes("GridFixture", i & 1 != 0, i & 2 != 0, true)).unwrap();
    }
    fs::write(root.join("single.ttf"), font_bytes("GridSingle", false, false, true)).unwrap();
    let result = process::Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .env(MARKER, test)
        .env("GRIDCRAFT_PDF_FONT_DIR", &root)
        .output()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&result.stderr));
}
