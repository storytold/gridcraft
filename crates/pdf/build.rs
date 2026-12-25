use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Component, Path, PathBuf},
};

const MAX_FONTS: usize = 128;
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

#[cfg_attr(test, allow(dead_code))]
fn main() -> Result<(), String> {
    println!("cargo:rerun-if-env-changed=CRAFT_FONTS_DIR");
    println!("cargo:rerun-if-env-changed=CRAFT_FONTS_REQUIRED");
    println!("cargo:rerun-if-env-changed=GRIDCRAFT_REQUIRE_THAI_FONT");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ARCH");

    let wasm = env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "wasm32");
    let required = env::var_os("CRAFT_FONTS_REQUIRED").is_some();
    let thai_required = !wasm && env::var_os("GRIDCRAFT_REQUIRE_THAI_FONT").is_some();
    let configured = env::var_os("CRAFT_FONTS_DIR").map(PathBuf::from);
    let bundle = match configured {
        Some(path) => match load_bundle(&path) {
            Ok(bundle) => Some(bundle),
            Err(error) if required || thai_required => return Err(error),
            Err(error) => {
                println!("cargo:warning=building without craft-fonts: {error}");
                None
            }
        },
        None if required || thai_required => return Err("CRAFT_FONTS_REQUIRED or GRIDCRAFT_REQUIRE_THAI_FONT needs CRAFT_FONTS_DIR".into()),
        None => None,
    };

    let mut tables = String::new();
    for script in &SCRIPTS {
        let entries = match &bundle {
            Some((root, entries)) => shaped_font_entries(root, entries, script),
            None => Ok(String::new()),
        };
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) if required => return Err(error),
            Err(error) => {
                println!("cargo:warning=building without bundled {} fonts: {error}", script.name);
                String::new()
            }
        };
        writeln!(tables, "pub(crate) static {}: &[(&str, &[u8])] = &[\n{entries}];", script.table)
            .map_err(|error| format!("generating {} font catalog: {error}", script.name))?;
    }
    write_generated("shaped_fonts.rs", tables)?;

    // The web UI owns its font budget. PDF faces are supplied per export through `pdfFonts`,
    // so this crate must not add the desktop font manifest to the WASM binary.
    let mut catalog = String::from("pub const CRAFT_FONTS: &[(&str, &[u8])] = &[];\n");
    if !wasm && let Some((root, entries)) = &bundle {
        match generated_catalog(root, entries, thai_required) {
            Ok(generated) => catalog = generated,
            Err(error) if required || thai_required => return Err(error),
            Err(error) => println!("cargo:warning=building without bundled TrueType PDF fonts: {error}"),
        }
    }
    write_generated("craft_fonts.rs", catalog)
}

fn write_generated(file: &str, contents: String) -> Result<(), String> {
    let out_dir = env::var_os("OUT_DIR").ok_or_else(|| "OUT_DIR is missing".to_string())?;
    let out = PathBuf::from(out_dir).join(file);
    fs::write(&out, contents).map_err(|error| format!("writing {}: {error}", out.display()))
}

struct ManifestEntry {
    line_number: usize,
    family: String,
    style: String,
    file: String,
    scripts: String,
    licence_file: String,
    checksum: String,
}

fn load_bundle(path: &Path) -> Result<(PathBuf, Vec<ManifestEntry>), String> {
    let root = path.canonicalize().map_err(|error| format!("CRAFT_FONTS_DIR={}: {error}", path.display()))?;
    let manifest = root.join("fonts/manifest.txt");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let text = String::from_utf8(read_font_input(&manifest, 1 << 20)?).map_err(|error| format!("{}: {error}", manifest.display()))?;
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_number = index + 1;
        let fields: Vec<_> = line.split(" | ").map(str::trim).collect();
        let [family, style, file, scripts, _licence, licence_file, checksum, _source] = fields.as_slice() else {
            return Err(format!("{}:{line_number}: expected eight manifest fields separated by a pipe delimiter", manifest.display()));
        };
        entries.push(ManifestEntry {
            line_number,
            family: family.to_string(),
            style: style.to_string(),
            file: file.to_string(),
            scripts: scripts.to_string(),
            licence_file: licence_file.to_string(),
            checksum: checksum.to_string(),
        });
    }
    Ok((root, entries))
}

impl ManifestEntry {
    fn read_font(&self, root: &Path) -> Result<(PathBuf, Vec<u8>), String> {
        let path = checked_manifest_path(root, &self.file, self.line_number)?;
        let licence = checked_manifest_path(root, &self.licence_file, self.line_number)?;
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rerun-if-changed={}", licence.display());
        let bytes = read_font_input(&path, MAX_FONT_BYTES)?;
        if sha256(&bytes) != self.checksum {
            return Err(format!("checksum mismatch for {}", self.file));
        }
        Ok((path, bytes))
    }
}

/// A script PDF export shapes, as craft-fonts' manifest names it, with letters its faces must draw.
struct Script {
    code: &'static str,
    name: &'static str,
    table: &'static str,
    sample: &'static str,
    /// Every craft-fonts checkout must have a face for it.
    required: bool,
}

const SCRIPTS: [Script; 3] = [
    Script { code: "Arab", name: "Arabic", table: "ARABIC_FONTS", sample: "العربية١٢٣", required: true },
    Script {
        code: "Deva", name: "Devanagari", table: "DEVANAGARI_FONTS", sample: "हिन्दीक्षेत्र१२३", required: false
    },
    Script {
        code: "Gujr", name: "Gujarati", table: "GUJARATI_FONTS", sample: "ગુજરાતીક્ષેત્ર૧૨૩", required: false
    },
];

/// Embed only shaped-script fallback faces from the optional, separately licensed font bundle.
fn shaped_font_entries(root: &Path, entries: &[ManifestEntry], script: &Script) -> Result<String, String> {
    use skrifa::MetadataProvider;

    let mut out = String::new();
    let mut has_regular = false;
    for entry in entries.iter().filter(|entry| entry.scripts.split(',').any(|code| code.trim() == script.code)) {
        let (path, bytes) = entry.read_font(root)?;
        let ManifestEntry { family, style, file, .. } = entry;
        let font = skrifa::FontRef::from_index(&bytes, 0).map_err(|error| format!("invalid {} font {file}: {error:?}", script.name))?;
        if !script.sample.chars().all(|character| font.charmap().map(character).is_some()) {
            return Err(format!("{file} lacks {} glyphs", script.name));
        }
        writeln!(out, "    ({:?}, include_bytes!({:?})),", format!("craft:{family}:{style}"), path)
            .map_err(|error| format!("generating {} font catalog: {error}", script.name))?;
        has_regular |= style != "Bold";
    }
    if out.is_empty() && script.required {
        return Err(format!("craft-fonts manifest contains no {} face; update the checkout", script.name));
    }
    if !out.is_empty() && !has_regular {
        return Err(format!("craft-fonts manifest has only bold {} faces; regular text needs a regular or variable face", script.name));
    }
    Ok(out)
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn checked_manifest_path(root: &Path, relative: &str, line_number: usize) -> Result<PathBuf, String> {
    let relative_path = Path::new(relative);
    if relative_path.is_absolute()
        || relative_path.components().any(|part| matches!(part, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(format!("manifest line {line_number}: path must stay inside the checkout: {relative}"));
    }
    let canonical_root = root.canonicalize().map_err(|error| format!("{}: {error}", root.display()))?;
    let path = root.join(relative_path).canonicalize().map_err(|error| format!("{relative}: {error}"))?;
    if !path.starts_with(&canonical_root) {
        return Err(format!("manifest line {line_number}: path resolves outside the checkout: {relative}"));
    }
    Ok(path)
}

fn bundled_scripts(scripts: &str) -> bool {
    !scripts.is_empty() && scripts.split(',').all(|script| matches!(script.trim(), "Latn" | "Grek" | "Cyrl" | "Thai" | "Geor" | "Zyyy" | "Zinh"))
}

fn has_truetype_outlines(bytes: &[u8]) -> bool {
    let count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
    (1..=128).contains(&count) && (0..count).all(|index| ttf_parser::Face::parse(bytes, index).is_ok_and(|face| face.tables().glyf.is_some()))
}

fn manifest_fonts(root: &Path, entries: &[ManifestEntry]) -> Result<Vec<(String, PathBuf)>, String> {
    let mut fonts = Vec::new();
    let mut total_bytes = 0u64;

    for entry in entries.iter().filter(|entry| bundled_scripts(&entry.scripts)) {
        let (path, bytes) = entry.read_font(root)?;
        if !has_truetype_outlines(&bytes) {
            continue;
        }
        total_bytes = total_bytes.checked_add(bytes.len() as u64).ok_or_else(|| "craft-fonts total size overflow".to_string())?;
        if total_bytes > MAX_FONT_BYTES {
            return Err(format!("fonts in the manifest exceed the {MAX_FONT_BYTES}-byte build limit"));
        }
        fonts.push((entry.file.clone(), path));
        if fonts.len() > MAX_FONTS {
            return Err(format!("fonts/manifest.txt contains more than {MAX_FONTS} font files"));
        }
    }
    Ok(fonts)
}

fn has_thai_glyphs(bytes: &[u8]) -> bool {
    let count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
    (0..count).any(|index| {
        ttf_parser::Face::parse(bytes, index).is_ok_and(|face| "ภาษาไทย".chars().all(|ch| face.glyph_index(ch).is_some_and(|glyph| glyph.0 != 0)))
    })
}

fn generated_catalog(root: &Path, entries: &[ManifestEntry], thai_required: bool) -> Result<String, String> {
    let mut generated = String::from("pub const CRAFT_FONTS: &[(&str, &[u8])] = &[\n");
    let mut has_thai = false;
    for (relative, path) in manifest_fonts(root, entries)? {
        if thai_required && !has_thai {
            has_thai = has_thai_glyphs(&read_font_input(&path, MAX_FONT_BYTES)?);
        }
        let absolute = path.to_string_lossy();
        writeln!(generated, "({relative:?}, include_bytes!({absolute:?})),").map_err(|error| format!("generating TrueType font catalog: {error}"))?;
    }
    generated.push_str("];\n");
    if thai_required && !has_thai {
        return Err("craft-fonts manifest contains no Thai TrueType face".into());
    }
    Ok(generated)
}

fn read_font_input(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file = fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{} exceeds the font input size limit", path.display()));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_bundle_excludes_unneeded_scripts_even_when_they_also_cover_latin() {
        for scripts in ["Thai", "Thai,Latn", "Geor", "Latn,Grek,Cyrl,Zyyy,Zinh"] {
            assert!(bundled_scripts(scripts), "{scripts}");
        }
        for scripts in ["", "Jpan,Latn", "Hans,Latn", "Arab", "Deva", "Unknown"] {
            assert!(!bundled_scripts(scripts), "{scripts}");
        }
        assert!(!has_truetype_outlines(b"OTTO"));
        assert!(!has_truetype_outlines(b"not a font"));
    }

    #[test]
    fn generated_bundle_only_contains_supported_truetype_faces() {
        let Some(root) = env::var_os("CRAFT_FONTS_DIR") else {
            assert!(env::var_os("GRIDCRAFT_REQUIRE_THAI_FONT").is_none(), "CI must exercise the font manifest filter");
            return;
        };
        let (root, entries) = load_bundle(Path::new(&root)).expect("craft-fonts manifest should load");
        let fonts = manifest_fonts(&root, &entries).expect("manifest fonts should validate");
        let generated =
            generated_catalog(&root, &entries, env::var_os("GRIDCRAFT_REQUIRE_THAI_FONT").is_some()).expect("font catalog should generate");
        for (relative, path) in fonts {
            assert!(has_truetype_outlines(&fs::read(path).expect("font should be readable")), "{relative}");
            assert!(generated.contains(&relative));
        }
        assert!(!generated.contains("NotoSansCJKsc-Regular.otf"));
        assert!(!generated.contains("NotoSansArabic.ttf"));
    }

    #[test]
    fn thai_requirement_checks_glyph_coverage_instead_of_paths() {
        let Some(root) = env::var_os("CRAFT_FONTS_DIR") else { return };
        let (root, entries) = load_bundle(Path::new(&root)).unwrap();
        let thai = entries.iter().find(|entry| entry.scripts.split(',').any(|script| script.trim() == "Thai")).unwrap();
        let symbols = entries.iter().find(|entry| entry.file.ends_with("NotoSansSymbols2-Regular.ttf")).unwrap();
        let thai_bytes = thai.read_font(&root).unwrap().1;
        let symbols_bytes = symbols.read_font(&root).unwrap().1;
        let test_root = env::temp_dir().join(format!("gridcraft-Thai-font-test-{}", std::process::id()));
        fs::create_dir_all(&test_root).unwrap();
        fs::write(test_root.join("licence.txt"), "test").unwrap();
        let entry_for = |bytes: &[u8]| {
            fs::write(test_root.join("neutral.ttf"), bytes).unwrap();
            ManifestEntry {
                line_number: 1,
                family: "Test".into(),
                style: "Regular".into(),
                file: "neutral.ttf".into(),
                scripts: "Thai".into(),
                licence_file: "licence.txt".into(),
                checksum: sha256(bytes),
            }
        };
        let renamed_thai = entry_for(&thai_bytes);
        assert!(generated_catalog(&test_root, &[renamed_thai], true).is_ok());
        let non_thai = entry_for(&symbols_bytes);
        assert!(generated_catalog(&test_root, &[non_thai], true).is_err());
        fs::remove_dir_all(test_root).unwrap();
    }
}
