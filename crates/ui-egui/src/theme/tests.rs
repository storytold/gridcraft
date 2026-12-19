use super::*;
use crate::i18n::Language;

#[test]
/// Loaded script-fallback faces end each role chain just before the craft fonts, in the language's order.
fn fallback_faces_are_appended_to_every_family() {
    // Structural: whatever loaded, the non-Latin fallback keys must sit at the end of each chain
    // (after the Latin/default fonts) so Latin still wins for Latin text, in the language's order.
    for han in [HanOrder::Chinese, HanOrder::Japanese] {
        let language = if han == HanOrder::Japanese { Language::Ja } else { Language::Zh };
        let fonts = font_definitions_for_language(language);
        let fb_keys: Vec<String> = fallback_faces(han).into_iter().map(|(k, _)| k.to_string()).filter(|k| fonts.font_data.contains_key(k)).collect();
        if fb_keys.is_empty() {
            return; // no fallback face on this machine (minimal Linux)
        }
        for role in [UI, UI_BOLD, CELL, CELL_BOLD, CELL_ITALIC, CELL_BOLD_ITALIC, SERIF, MONO, MATH, MATH_ITALIC, MATH_BOLD] {
            let chain = fonts.families.get(&FontFamily::Name(role.into())).map(Vec::as_slice).unwrap_or_default();
            // The optional craft-fonts faces follow the system fallbacks at the very end.
            let end = chain.iter().rposition(|k| !k.starts_with("craft-")).map_or(0, |i| i + 1);
            assert!(end >= fb_keys.len(), "{role} chain too short for its fallback");
            assert_eq!(&chain[end - fb_keys.len()..end], fb_keys.as_slice(), "{role} must end its non-craft chain with the fallback faces");
        }
    }
}

#[test]
/// Every font family ends with exactly the permitted craft faces in manifest order.
fn craft_fonts_are_the_last_fallback_in_every_family() {
    // Ordering: app/bundled faces, Hack/emoji, system script fallbacks, permitted craft faces.
    // A craft face must never displace a system face that already covers a glyph.
    let fonts = font_definitions_for_language(Language::En);
    let expected: Vec<String> = craft_font_faces().into_iter().map(|(key, _)| key).collect();
    if expected.is_empty() {
        return; // optional input absent
    }
    for (family, chain) in &fonts.families {
        let first = chain.iter().position(|k| k.starts_with("craft-")).unwrap_or(chain.len());
        assert_eq!(&chain[first..], expected.as_slice(), "{family:?} must end with exactly the permitted craft faces in manifest order");
    }
}

#[test]
/// Skips on wasm or when required mode is off; a required native build must embed LXGW with `Hani`/`Hans`.
fn a_required_native_build_embeds_the_chinese_face() {
    if cfg!(target_arch = "wasm32") || !craft_fonts_required() {
        return;
    }
    assert!(
        chinese_font_loaded(),
        "CRAFT_FONTS_REQUIRED=1 native builds must embed the LXGW Chinese face from fonts/simplified-chinese-manifest.txt"
    );
    let face = craft_font_scripts().find(|(f, s, _)| *f == "LXGW WenKai Lite" && *s == "Regular");
    assert_eq!(face.map(|(_, _, scripts)| scripts), Some(["Hani", "Hans"].as_slice()), "the Chinese manifest's script tags are asserted");
}

#[test]
/// No embedded craft face belongs to the barred Noto CJK, Adobe or Source families.
fn barred_faces_never_enter_the_font_set() {
    for (family, _, _) in craft_font_scripts() {
        assert!(!family.contains("CJK"), "the barred Noto CJK collection must never be embedded: {family}");
        assert!(!family.starts_with("Source ") && !family.starts_with("Adobe "), "a barred Adobe/Source face was embedded: {family}");
    }
}

#[test]
/// Skips when craft fonts are absent unless required mode is set; otherwise the required faces and their exact script tags are embedded.
fn the_required_craft_faces_keep_their_exact_scripts() {
    if !craft_fonts_loaded() {
        assert!(!craft_fonts_required(), "CRAFT_FONTS_REQUIRED=1 but no craft-fonts faces were embedded");
        return;
    }
    let faces: Vec<_> = craft_font_scripts().collect();
    for (family, style, scripts) in [
        ("BIZ UDPGothic", "Regular", ["Jpan", "Latn"].as_slice()),
        ("BIZ UDPGothic", "Bold", ["Jpan", "Latn"].as_slice()),
        ("NanumGothic", "Regular", ["Hang", "Kore"].as_slice()),
        ("Noto Sans Symbols", "Regular", ["Zsym"].as_slice()),
        ("Noto Sans Symbols 2", "Regular", ["Zsym"].as_slice()),
        ("Noto Sans Arabic", "Regular", ["Arab"].as_slice()),
    ] {
        assert!(
            faces.iter().any(|(f, s, declared)| *f == family && *s == style && *declared == scripts),
            "{family} {style} with {scripts:?} must be embedded; got {faces:?}"
        );
    }
}

#[test]
/// Interface text maps unbundled `⌃`, `✓` and `✕` to readable chrome fallbacks; document text is not rewritten.
fn available_text_maps_unbundled_chrome_symbols() {
    // No bundled face has ⌃ ✓ ✕; chrome text must show ^ ✔ × instead of tofu. Document text is
    // never rewritten: this helper is only used for interface tooltips.
    let ctx = egui::Context::default();
    ctx.set_fonts(FontDefinitions::default());
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        assert_eq!(available_text(ui, "Show Formulas (⌃`) ✓ ✕"), "Show Formulas (^`) ✔ ×");
    });
    out.textures_delta.clear();
}

#[test]
fn interface_families_fall_back_to_the_cell_font() {
    // Structural (#349): the formula bar, name box and dialogs draw every script the cells can,
    // so each interface chain carries the cell face, ahead of the script fallback faces.
    let fonts = font_definitions_for_language(Language::En);
    let cell = format!("sys-{CELL}");
    if !fonts.font_data.contains_key(&cell) {
        return; // no system cell font on this machine
    }
    let fb: Vec<String> = fallback_faces(HanOrder::Chinese).into_iter().map(|(k, _)| k.to_string()).collect();
    for family in [FontFamily::Proportional, FontFamily::Name(UI.into()), FontFamily::Name(UI_BOLD.into()), FontFamily::Name(MONO.into())] {
        let chain = fonts.families.get(&family).cloned().unwrap_or_default();
        let at = chain.iter().position(|k| *k == cell);
        assert!(at.is_some(), "{family:?} lacks the cell face: {chain:?}");
        let first_fb = chain.iter().position(|k| fb.contains(k)).unwrap_or(chain.len());
        assert!(at.unwrap_or(usize::MAX) < first_fb, "{family:?}: cell face must precede the script faces");
    }
}

#[test]
fn language_reorders_only_the_han_faces() {
    let keys = |han| fallback_faces(han).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
    assert_eq!(
        keys(HanOrder::Japanese),
        [
            "sys-cjk-han-ja",
            "sys-cjk-han-zh",
            "sys-cjk-hangul",
            "sys-thai",
            "sys-lao",
            "sys-hebrew",
            "sys-arabic",
            "sys-devanagari",
            "sys-bengali",
            "sys-gurmukhi",
            "sys-gujarati",
            "sys-odia",
            "sys-tamil",
            "sys-telugu",
            "sys-kannada",
            "sys-malayalam",
            "sys-latin",
            "sys-symbols",
            "sys-symbols-2"
        ]
    );
    assert_eq!(
        keys(HanOrder::Chinese),
        [
            "sys-cjk-han-zh",
            "sys-cjk-han-ja",
            "sys-cjk-hangul",
            "sys-thai",
            "sys-lao",
            "sys-hebrew",
            "sys-arabic",
            "sys-devanagari",
            "sys-bengali",
            "sys-gurmukhi",
            "sys-gujarati",
            "sys-odia",
            "sys-tamil",
            "sys-telugu",
            "sys-kannada",
            "sys-malayalam",
            "sys-latin",
            "sys-symbols",
            "sys-symbols-2"
        ]
    );
    assert_eq!(HanOrder::of(Language::Ja), HanOrder::Japanese);
    for l in [Language::En, Language::Zh, Language::Ko, Language::Ru, Language::PtBr, Language::De, Language::Cs, Language::Fr, Language::Tr] {
        assert_eq!(HanOrder::of(l), HanOrder::Chinese, "{l:?} shares the default order (no font rebuild)");
    }
}

#[test]
/// The Latin Extended fallback catches only what the script faces above leave: DejaVu Sans also
/// maps Hebrew and Arabic, so every script face must precede it.
fn latin_extended_fallback_follows_every_script_face() {
    for han in [HanOrder::Japanese, HanOrder::Chinese] {
        let keys: Vec<&str> = fallback_faces(han).into_iter().map(|(k, _)| k).collect();
        let latin = keys.iter().position(|k| *k == "sys-latin").expect("sys-latin is a fallback face");
        let symbols = keys.iter().position(|k| *k == "sys-symbols").expect("sys-symbols is a fallback face");
        assert_eq!(latin + 1, symbols, "sys-latin sits immediately before the symbol faces");
        for script in [
            "sys-cjk-han-ja",
            "sys-cjk-han-zh",
            "sys-cjk-hangul",
            "sys-thai",
            "sys-lao",
            "sys-hebrew",
            "sys-arabic",
            "sys-devanagari",
            "sys-bengali",
            "sys-gurmukhi",
            "sys-gujarati",
            "sys-odia",
            "sys-tamil",
            "sys-telugu",
            "sys-kannada",
            "sys-malayalam",
        ] {
            let at = keys.iter().position(|k| *k == script).unwrap_or_else(|| panic!("{script} missing from the fallback faces"));
            assert!(at < latin, "{script} must precede sys-latin");
        }
    }
}

#[test]
/// Hebrew and Arabic resolve before the Latin fallback: in every family that carries the script
/// faces, the first face mapping each sample is never sys-latin, and sys-hebrew/sys-arabic are
/// ahead of it. A fontconfig-preferred Arabic face may resolve Arabic first, as designed.
fn hebrew_and_arabic_resolve_before_the_latin_fallback() {
    let fonts = font_definitions_for_language(Language::En);
    for (key, sample) in [("sys-hebrew", "אבג"), ("sys-arabic", "العربية")] {
        if !fonts.font_data.contains_key(key) {
            eprintln!("skipped {key}: no face installed");
            continue;
        }
        let mut checked = 0;
        for (family, chain) in &fonts.families {
            // Monospace and the default families do not carry the script fallbacks.
            let Some(at) = chain.iter().position(|k| k == key) else { continue };
            checked += 1;
            let first =
                chain.iter().find(|k| fonts.font_data.get(*k).is_some_and(|d| face_covers(d, sample))).expect("the script face maps its sample");
            assert_ne!(first.as_str(), "sys-latin", "{sample:?} must not resolve through sys-latin in {family:?}");
            if let Some(latin) = chain.iter().position(|k| k == "sys-latin") {
                assert!(at < latin, "{key} must precede sys-latin in {family:?}");
            }
            let data = fonts.font_data.get(key).expect("the chain only names loaded faces");
            assert!(face_covers(data, sample), "{key} is loaded but does not map {sample:?}");
        }
        assert!(checked > 0, "no family carries {key}");
    }
}

#[test]
/// The Latin fallback lists every DejaVu candidate before the first Noto candidate, and every Noto
/// candidate before the first Carlito candidate, whatever the host has installed.
fn latin_fallback_groups_families_in_preference_order() {
    let paths: Vec<String> = super::font_fallback::latin().into_iter().map(|(p, _)| p).collect();
    let file = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_ascii_lowercase();
    let is_dejavu = |p: &str| file(p) == "dejavusans.ttf";
    let is_noto = |p: &str| matches!(file(p).as_str(), "notosans-regular.ttf" | "notosans[wght].ttf");
    let is_carlito = |p: &str| file(p) == "carlito-regular.ttf";
    let first_noto = paths.iter().position(|p| is_noto(p)).expect("a Noto candidate");
    let first_carlito = paths.iter().position(|p| is_carlito(p)).expect("a Carlito candidate");
    assert!(paths.iter().any(|p| is_dejavu(p)), "DejaVu candidates exist");
    for (i, path) in paths.iter().enumerate() {
        if is_dejavu(path) {
            assert!(i < first_noto, "DejaVu candidate after the first Noto candidate: {path}");
        }
        if is_noto(path) {
            assert!(i < first_carlito, "Noto candidate after the first Carlito candidate: {path}");
        }
    }
}

/// A deterministic covering fixture for the Latin fallback test: the bundled Ubuntu face with a
/// synthetic cmap that maps ẞ and ự to its existing S and u glyphs. No font file is added to the
/// repository; this lets the loader's "later covering candidate" path run on any host.
fn covering_latin_fixture() -> Option<Vec<u8>> {
    let mut font = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
    let num_tables = u16::from_be_bytes([font[4], font[5]]) as usize;
    let cmap_rec = (0..num_tables).map(|i| 12 + i * 16).find(|&r| &font[r..r + 4] == b"cmap")?;
    let (s_glyph, u_glyph) = {
        use skrifa::MetadataProvider;
        let face = skrifa::FontRef::from_index(&font, 0).ok()?;
        let cmap = face.charmap();
        (u16::try_from(cmap.map('S')?.to_u32()).ok()?, u16::try_from(cmap.map('u')?.to_u32()).ok()?)
    };
    // One format-4 subtable: ẞ and ự map to the S and u glyphs, followed by the 0xFFFF sentinel.
    let segs = [(0x1E9Eu16, s_glyph), (0x1EF1u16, u_glyph), (0xFFFFu16, 0u16)];
    let mut sub = Vec::new();
    let length = (16 + 8 * segs.len()) as u16;
    for v in [4u16, length, 0, (segs.len() * 2) as u16, 4, 1, 2] {
        sub.extend_from_slice(&v.to_be_bytes());
    }
    for (code, _) in segs {
        sub.extend_from_slice(&code.to_be_bytes());
    }
    sub.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
    for (code, _) in segs {
        sub.extend_from_slice(&code.to_be_bytes());
    }
    for (i, (code, glyph)) in segs.iter().enumerate() {
        let delta = if i + 1 == segs.len() { 1u16 } else { glyph.wrapping_sub(*code) };
        sub.extend_from_slice(&delta.to_be_bytes());
    }
    for _ in segs {
        sub.extend_from_slice(&0u16.to_be_bytes());
    }
    // cmap header + one Windows Unicode BMP encoding record pointing at offset 12.
    let mut cmap = Vec::new();
    cmap.extend_from_slice(&0u16.to_be_bytes());
    cmap.extend_from_slice(&1u16.to_be_bytes());
    cmap.extend_from_slice(&3u16.to_be_bytes());
    cmap.extend_from_slice(&1u16.to_be_bytes());
    cmap.extend_from_slice(&12u32.to_be_bytes());
    cmap.extend_from_slice(&sub);
    while !font.len().is_multiple_of(4) {
        font.push(0);
    }
    let offset = font.len() as u32;
    let length = cmap.len() as u32;
    let checksum = cmap.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    });
    font.extend_from_slice(&cmap);
    font[cmap_rec + 4..cmap_rec + 8].copy_from_slice(&checksum.to_be_bytes());
    font[cmap_rec + 8..cmap_rec + 12].copy_from_slice(&offset.to_be_bytes());
    font[cmap_rec + 12..cmap_rec + 16].copy_from_slice(&length.to_be_bytes());
    Some(font)
}

/// A uniquely created temporary directory removed automatically when dropped.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn create(label: &str) -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!("gridcraft-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
/// The Latin loader rejects a readable face that lacks ẞ/ự and takes a later candidate that maps
/// them; with no covering candidate it installs nothing.
fn latin_fallback_checks_the_loaded_face_covers_the_glyphs() {
    use super::font_fallback::latin_covers;
    let dir = TempDir::create("latin-coverage").expect("temp dir");
    let incomplete_path = dir.path().join("incomplete.ttf");
    std::fs::write(&incomplete_path, epaint_default_fonts::UBUNTU_LIGHT).expect("font fixture");
    let incomplete = incomplete_path.to_string_lossy().into_owned();
    assert!(!latin_covers(&try_load(&[(incomplete.as_str(), 0)]).expect("the fixture parses")), "the fixture lacks ẞ and ự");

    let mut none = FontDefinitions::default();
    let loaded = load_faces(&mut none, vec![("sys-latin", vec![(incomplete.clone(), 0)])], Vec::new());
    assert!(loaded.is_empty(), "a face without ẞ/ự is not accepted");
    assert!(!none.font_data.contains_key("sys-latin"));

    let covering_path = dir.path().join("covering.ttf");
    std::fs::write(&covering_path, covering_latin_fixture().expect("covering fixture")).expect("write covering fixture");
    let covering = covering_path.to_string_lossy().into_owned();
    assert!(latin_covers(&try_load(&[(covering.as_str(), 0)]).expect("the covering fixture parses")), "the covering fixture maps ẞ and ự");

    let mut fonts = FontDefinitions::default();
    let loaded = load_faces(&mut fonts, vec![("sys-latin", vec![(incomplete, 0), (covering, 0)])], Vec::new());
    assert_eq!(loaded, vec!["sys-latin".to_string()], "the later covering candidate is loaded");
    let face = fonts.font_data.get("sys-latin").expect("loaded");
    assert!(latin_covers(face), "the loaded face maps ẞ and ự");
}

#[test]
fn cjk_fallback_probes_flatpak_fonts_with_the_correct_locale_faces() {
    // Exercise the candidates the fallback loader actually consumes, not just the directory
    // constant. This must work on CI without an installed CJK font or a Flatpak runtime.
    for (candidates, face) in [(cjk_han_japanese(), 0), (cjk_han_simplified(), 2), (cjk_hangul(), 1)] {
        for directory in [
            "/run/host/fonts/opentype/noto",
            "/run/host/fonts/google-noto-cjk",
            "/run/host/fonts/noto-cjk",
            "/run/host/fonts/truetype/noto",
            "/run/host/fonts/noto",
            "/run/host/fonts/truetype",
            "/run/host/fonts/TTF",
            "/run/host/fonts",
            "/run/host/local-fonts",
            "/run/host/local-fonts/noto-cjk",
            "/run/host/user-fonts",
        ] {
            let path = format!("{directory}/NotoSansCJK-Regular.ttc");
            assert!(candidates.contains(&(path.clone(), face)), "missing Flatpak CJK candidate {path}, face {face}");
        }
    }
    let chinese = cjk_han_simplified();
    assert!(chinese.contains(&("/run/host/fonts/truetype/wqy/wqy-microhei.ttc".into(), 0)));
    assert!(chinese.contains(&("/run/host/fonts/wenquanyi/wqy-microhei.ttc".into(), 0)));
}

#[test]
/// A font file shared by several fallback scripts is loaded once, with one shared font blob rather than a copy per script.
fn fallback_faces_load_each_file_once() {
    // The region-merged Noto Sans CJK .ttc serves Japanese, Chinese and Hangul; it must be loaded
    // once, not once per script (tens of MB each).
    for language in [Language::En, Language::Ja] {
        let fonts = font_definitions_for_language(language);
        let present: Vec<&Arc<FontData>> = fallback_faces(HanOrder::of(language)).into_iter().filter_map(|(k, _)| fonts.font_data.get(k)).collect();
        for (i, a) in present.iter().enumerate() {
            for b in present.iter().skip(i + 1) {
                assert!(!std::sync::Arc::ptr_eq(&a.font, &b.font), "the same font file is loaded for two fallback scripts");
            }
        }
    }
}

#[test]
/// Checks that the proportional and cell families have glyphs for every present script sample; samples with no system or craft face are printed as skipped.
fn fallback_covers_its_script() {
    // Real glyph check, per script: the proportional family (what cells and the UI use) must
    // have a glyph for every non-space character in the sample. A script runs when a system
    // face or the optional craft-fonts input provides one; the printed skip is a recorded
    // gate, and a present face that is not wired in fails.
    type Case = (&'static str, Vec<(String, u32)>, &'static str);
    let cases: [Case; 20] = [
        ("sys-cjk-han-ja", cjk_han_japanese(), "カテゴリ"),
        // Chinese uses a system Han face or the native-only permitted LXGW craft face; the
        // barred Noto CJK collection never supplies it.
        ("sys-cjk-han-zh", cjk_han_simplified(), "页面布局 客户端配置"),
        ("sys-cjk-hangul", cjk_hangul(), "한글"),
        ("sys-thai", thai(), "ทดสอบ"),
        ("sys-lao", lao(), "ພາສາລາວ"),
        ("sys-hebrew", hebrew(), "עברית"),
        ("sys-arabic", arabic(), "العربية١٢٣"),
        // Indian scripts, each with a conjunct or a vowel sign the shaper has to place.
        ("sys-devanagari", indic(Indic::Devanagari), "हिन्दी क्षेत्र"),
        ("sys-bengali", indic(Indic::Bengali), "বাংলা ক্ষেত্র"),
        ("sys-gurmukhi", indic(Indic::Gurmukhi), "ਪੰਜਾਬੀ"),
        ("sys-gujarati", indic(Indic::Gujarati), "ગુજરાતી"),
        ("sys-odia", indic(Indic::Odia), "ଓଡ଼ିଆ"),
        ("sys-tamil", indic(Indic::Tamil), "தமிழ் கொண்டு"),
        ("sys-telugu", indic(Indic::Telugu), "తెలుగు"),
        ("sys-kannada", indic(Indic::Kannada), "ಕನ್ನಡ"),
        ("sys-malayalam", indic(Indic::Malayalam), "മലയാളം"),
        ("craft-noto-sans-arabic", Vec::new(), "مرحبا"),
        ("craft-noto-sans-georgian", Vec::new(), "ქართული"),
        ("ui", candidates(UI), "Русский"),
        // Czech interface labels: every Czech accented letter, in both cases.
        ("ui", candidates(UI), "Příliš žluťoučký kůň úpěl ďábelské ódy ŘŠČŽÝÁÍÉÚŮĚŤĎŇÓ"),
    ];
    for language in [Language::En, Language::Ja] {
        let ctx = egui::Context::default();
        ctx.set_fonts(font_definitions_for_language(language));
        let mut out = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        out.textures_delta.clear(); // nothing consumes the atlas in a headless test
        for family in [FontFamily::Proportional, FontFamily::Name(CELL.into())] {
            let font = FontId::new(14.0, family.clone());
            for (key, cands, sample) in &cases {
                // A script runs when a system face or the optional craft-fonts input provides
                // one. The skip is printed: a missing fixture is a recorded gate, not a pass.
                let system = cands.iter().any(|(p, _)| std::path::Path::new(p).exists());
                if !system && !craft_fonts_cover(sample) {
                    eprintln!("skipped {key}: no system face and no craft-fonts face for {sample:?}");
                    continue;
                }
                let missing: String = sample.chars().filter(|c| !c.is_whitespace()).filter(|&c| !ctx.fonts_mut(|f| f.has_glyph(&font, c))).collect();
                assert!(missing.is_empty(), "{key} is present but {sample:?} has no glyph for {missing:?} ({language:?}, {family:?})");
            }
        }
    }
}

#[test]
/// A preferred Arabic file keeps the system Arabic faces from loading it again only once it is
/// loaded: one that failed to load leaves them free to load it.
fn an_unloaded_preferred_arabic_file_does_not_block_the_system_face() {
    let dir = std::env::temp_dir().join(format!("gridcraft-theme-preferred-arabic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("Arabic.ttf");
    std::fs::write(&path, epaint_default_fonts::UBUNTU_LIGHT).expect("font fixture");
    let path = path.to_string_lossy().into_owned();
    let preferred = || Some((path.clone(), 0));
    let faces = || vec![("sys-arabic", vec![(path.clone(), 0)])];

    let mut fonts = FontDefinitions::default();
    let loaded = preferred_file(&fonts, preferred());
    assert!(loaded.is_empty(), "a preferred face that did not load reserves no file");
    assert_eq!(load_faces(&mut fonts, faces(), loaded), ["sys-arabic"]);

    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(PREFERRED_ARABIC.into(), Arc::new(FontData::from_static(epaint_default_fonts::UBUNTU_LIGHT)));
    let loaded = preferred_file(&fonts, preferred());
    assert_eq!(loaded, std::slice::from_ref(&path));
    assert!(load_faces(&mut fonts, faces(), loaded).is_empty(), "a loaded preferred file is not loaded a second time");
    assert!(!fonts.font_data.contains_key("sys-arabic"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn with_installed_latin_font() -> std::io::Result<FontDefinitions> {
    let dir = std::env::temp_dir().join(format!("gridcraft-theme-latin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("Ubuntu-Light.ttf");
    std::fs::write(&path, epaint_default_fonts::UBUNTU_LIGHT)?;
    let face = crate::fonts::Face { family: "Ubuntu".into(), names: vec!["Ubuntu".into()], path, index: 0, weight: 300.0, italic: false };
    let fonts = font_definitions_impl(Language::En, vec![("Ubuntu".into(), vec![face])], true);
    std::fs::remove_dir_all(&dir)?;
    Ok(fonts)
}

fn installed_latin_chains(fonts: &FontDefinitions) -> Vec<(FontFamily, Option<&Vec<String>>)> {
    [(false, false), (true, false), (false, true), (true, true)]
        .into_iter()
        .map(|(bold, italic)| {
            let family = FontFamily::Name(crate::fonts::role_key("Ubuntu", bold, italic).into());
            let chain = fonts.families.get(&family);
            (family, chain)
        })
        .collect()
}

fn chain_covers(fonts: &FontDefinitions, chain: &[String], ch: char) -> bool {
    use skrifa::MetadataProvider;
    chain
        .iter()
        .filter_map(|key| fonts.font_data.get(key))
        .any(|data| skrifa::FontRef::from_index((*data.font).as_ref(), data.index).is_ok_and(|font| font.charmap().map(ch).is_some()))
}

fn face_covers(data: &FontData, text: &str) -> bool {
    use skrifa::MetadataProvider;
    skrifa::FontRef::from_index((*data.font).as_ref(), data.index).is_ok_and(|font| text.chars().all(|ch| font.charmap().map(ch).is_some()))
}

#[test]
/// A workbook font with no Arabic or Hangul still shows them through the system script faces.
fn installed_latin_fonts_keep_system_script_fallbacks() {
    let _g = crate::fonts::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fonts = with_installed_latin_font().expect("Latin-only fixture");
    let loaded: Vec<&str> =
        fallback_faces(HanOrder::Chinese).into_iter().map(|(key, _)| key).filter(|key| fonts.font_data.contains_key(*key)).collect();
    for (family, chain) in installed_latin_chains(&fonts) {
        let chain = chain.expect("bound fixture family");
        for key in &loaded {
            assert!(chain.iter().any(|k| k == key), "{family:?} lost the {key} fallback");
        }
        if fonts.font_data.contains_key("sys-arabic") {
            assert!(chain_covers(&fonts, chain, 'ع'), "{family:?} has no glyph for ع");
        }
    }
}

#[test]
/// The craft Arabic face reaches workbook fonts and the pinned web set, without help from system faces.
fn the_craft_arabic_face_reaches_every_chain() {
    assert!(crate::craft_fonts_policy::web_allowed("Noto Sans Arabic", "Regular"));
    if !craft_fonts_cover("العربية١٢٣") {
        assert!(!craft_fonts_required(), "CRAFT_FONTS_REQUIRED=1 but no craft-fonts face covers Arabic");
        return;
    }
    let _g = crate::fonts::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut fonts = with_installed_latin_font().expect("Latin-only fixture");
    fonts.font_data.retain(|key, _| !key.starts_with("sys-"));
    for (family, chain) in installed_latin_chains(&fonts) {
        let chain = chain.expect("bound fixture family");
        assert!("العربية١٢٣".chars().all(|ch| chain_covers(&fonts, chain, ch)), "{family:?} has no Arabic glyphs");
    }
    let pinned = pinned_font_definitions();
    for (family, chain) in &pinned.families {
        assert!("العربية".chars().all(|ch| chain_covers(&pinned, chain, ch)), "pinned {family:?} has no Arabic glyphs");
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
/// fontconfig's Arabic face, when it has Arabic letters, comes first among the Arabic fallbacks in every chain (#229). A
/// UI or cell face with Arabic of its own sits ahead of every fallback and still draws Arabic first.
fn the_fontconfig_arabic_choice_comes_first() {
    assert_eq!(
        parse_fc_match("/home/u/.local/share/fonts/Vazirmatn-Regular.ttf\n0\n"),
        Some(("/home/u/.local/share/fonts/Vazirmatn-Regular.ttf".into(), 0))
    );
    assert_eq!(
        parse_fc_match("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc\n2\n"),
        Some(("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(), 2))
    );
    assert_eq!(parse_fc_match("/usr/share/fonts/a.ttf"), Some(("/usr/share/fonts/a.ttf".into(), 0)));
    assert_eq!(
        parse_fc_match("/usr/share/fonts/vazirmatn/Vazirmatn[wght].ttf\n262145\n"),
        Some(("/usr/share/fonts/vazirmatn/Vazirmatn[wght].ttf".into(), 1)),
        "a named instance's bits are not part of the face index"
    );
    assert_eq!(parse_fc_match(""), None);
    assert!(!covers_arabic(epaint_default_fonts::UBUNTU_LIGHT, 0), "a Latin-only face is not an Arabic choice");
    if fontconfig_arabic().is_some() {
        let fonts = font_definitions();
        for (family, chain) in fonts.families.iter().filter(|(_, chain)| chain.iter().any(|key| key.starts_with("sys-"))) {
            let preferred = chain.iter().position(|key| key == PREFERRED_ARABIC);
            let other_arabic = chain.iter().position(|key| key == "sys-arabic" || key.starts_with("craft-"));
            assert!(preferred.is_some(), "{family:?} lacks the preferred Arabic face");
            assert!(other_arabic.is_none_or(|other| preferred < Some(other)), "{family:?} puts another Arabic face first");
        }
        if let (Some(preferred), Some(system)) = (fonts.font_data.get(PREFERRED_ARABIC), fonts.font_data.get("sys-arabic")) {
            assert!((*preferred.font).as_ref() != (*system.font).as_ref(), "the system Arabic fallback is a different file from the preferred face");
        }
    }
}

#[test]
fn chromeos_font_layout_is_probed() {
    // #1762: Crostini mounts the host's fonts under /usr/share/fonts/chromeos, one folder per
    // family set; a script whose list misses it renders as tofu with the font installed.
    let probes = |cands: Vec<(String, u32)>, path: &str| cands.iter().any(|(p, _)| p == path);
    let cros = "/usr/share/fonts/chromeos";
    assert!(probes(thai(), &format!("{cros}/noto/NotoSansThai-Regular.ttf")));
    assert!(probes(hebrew(), &format!("{cros}/noto/NotoSansHebrew-Regular.ttf")));
    assert!(probes(arabic(), &format!("{cros}/noto/NotoSansArabic-Regular.ttf")));
    assert!(probes(cjk_han_japanese(), &format!("{cros}/notocjk/NotoSansCJK-Regular.ttc")));
    assert!(probes(cjk_han_simplified(), &format!("{cros}/notocjk/NotoSansCJK-Regular.ttc")));
    assert!(probes(cjk_hangul(), &format!("{cros}/notocjk/NotoSansCJK-Regular.ttc")));
    assert!(probes(symbols_more(), &format!("{cros}/noto/NotoSansSymbols2-Regular.ttf")));
    assert!(probes(candidates(UI), &format!("{cros}/noto/NotoSans-Regular.ttf")));
    assert!(probes(candidates(CELL), &format!("{cros}/crosextra/Carlito-Regular.ttf")));
}

#[test]
/// Empty, garbage, truncated and bad-index fonts are refused; a bad face is dropped from the definitions and `set_fonts` does not panic.
fn unparseable_font_files_are_rejected_not_fatal() {
    // #226: epaint panics in `set_fonts` on a face it can't parse ("An offset was out of
    // bounds"). Garbage, a truncated real font and a bad collection index must all be refused.
    let real = FontDefinitions::default().font_data.values().next().map(|fd| fd.bytes().to_vec()).unwrap_or_default();
    assert!(font_parses(&real, 0), "egui's own font must parse");
    assert!(!font_parses(b"", 0));
    assert!(!font_parses(&[0xAB; 64], 0));
    assert!(!font_parses(real.get(..20).unwrap_or_default(), 0), "a truncated font must be refused");
    assert!(!font_parses(&real, 3), "a single-face file has no face 3");

    // A bad face that slipped into the definitions is dropped (key and family entries), and the
    // context builds its fonts without panicking.
    let mut fonts = font_definitions();
    fonts.font_data.insert("sys-hebrew".into(), Arc::new(FontData::from_owned(vec![0, 1, 0, 0, 0, 0xFF, 0, 0])));
    for chain in fonts.families.values_mut() {
        chain.push("sys-hebrew".into());
    }
    drop_unparseable_fonts(&mut fonts);
    assert!(!fonts.font_data.contains_key("sys-hebrew"));
    assert!(fonts.families.values().all(|c| !c.iter().any(|k| k == "sys-hebrew")));
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.label("Hebrew עברית");
    });
    out.textures_delta.clear(); // nothing consumes the atlas in a headless test
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
/// A broken existing font candidate is skipped in favor of a later readable candidate.
fn try_load_skips_a_broken_candidate() {
    // A candidate that exists but is not a readable font must not win over a good one behind it.
    let dir = std::env::temp_dir().join(format!("gridcraft-font-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let bad = dir.join("broken.ttf");
    let good = dir.join("good.ttf");
    let real = FontDefinitions::default().font_data.values().next().map(|fd| fd.bytes().to_vec()).unwrap_or_default();
    let _ = std::fs::write(&bad, real.get(..40).unwrap_or_default());
    let _ = std::fs::write(&good, &real);
    let (bad_s, good_s) = (bad.to_string_lossy().into_owned(), good.to_string_lossy().into_owned());
    assert!(try_load(&[(bad_s.as_str(), 0)]).is_none());
    let loaded = try_load(&[(bad_s.as_str(), 0), (good_s.as_str(), 0)]);
    assert_eq!(loaded.map(|fd| fd.bytes().len()), Some(real.len()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
/// Repeated loads reuse one shared font blob, while a face the kept file does not contain is still refused.
fn interface_fonts_are_read_once_and_shared_with_egui() {
    // egui copies owned font bytes into its text engine and keeps the original too; borrowed
    // bytes it shares. A rebuild of the font set reuses the file read the first time.
    let path = std::env::temp_dir().join(format!("gridcraft-font-shared-{}.ttf", std::process::id()));
    std::fs::write(&path, epaint_default_fonts::UBUNTU_LIGHT).unwrap();
    let p = path.to_string_lossy().into_owned();
    let first = try_load(&[(p.as_str(), 0)]).unwrap();
    std::fs::remove_file(&path).unwrap();
    let second = try_load(&[(p.as_str(), 0)]).expect("kept from the first read");
    assert!(
        std::sync::Arc::ptr_eq(&first.font, &second.font),
        "interface font bytes must be one shared blob, so egui shares them instead of copying"
    );
    assert_eq!(first.bytes(), epaint_default_fonts::UBUNTU_LIGHT);
    assert!(try_load(&[(p.as_str(), 3)]).is_none(), "a face the kept file doesn't have is still refused");
}

#[test]
fn macos_bold_interface_face_is_drawn_unhinted() {
    // #1184: Helvetica Neue Bold's own TrueType hints close Cyrillic е into ө at 13 pt on a
    // Retina screen. Core Text never runs them, so on macOS the face goes unhinted like every
    // other app draws it; the regular face and the other platforms keep egui's default.
    let fonts = font_definitions_for_language(Language::En);
    let hinting = |key: &str| fonts.font_data.get(key).map(|fd| fd.tweak.hinting);
    if let Some(bold) = hinting(&format!("sys-{UI_BOLD}")) {
        assert_eq!(bold, if cfg!(target_os = "macos") { Some(false) } else { None });
    }
    if let Some(regular) = hinting(&format!("sys-{UI}")) {
        assert_eq!(regular, None, "only the bold face is affected");
    }
}

#[test]
fn fedora_package_folders_are_searched_after_the_other_linux_layouts() {
    // #1694: Fedora keeps each font family in its own package folder, so without these entries
    // no cell face is found there and bold and italic cells draw as regular text. Each comes
    // after the existing Linux folders for the same font, so wherever one of those matched,
    // nothing changes.
    let paths = |cands: Vec<(String, u32)>| cands.into_iter().map(|(p, _)| p).collect::<Vec<_>>();
    let cases: [(&str, Vec<String>, &str, &str); 9] = [
        (CELL, paths(candidates(CELL)), "google-carlito-fonts/Carlito-Regular.ttf", "/carlito/Carlito-Regular.ttf"),
        (CELL_BOLD, paths(candidates(CELL_BOLD)), "google-carlito-fonts/Carlito-Bold.ttf", "/carlito/Carlito-Bold.ttf"),
        (CELL_ITALIC, paths(candidates(CELL_ITALIC)), "google-carlito-fonts/Carlito-Italic.ttf", "/carlito/Carlito-Italic.ttf"),
        (CELL_BOLD_ITALIC, paths(candidates(CELL_BOLD_ITALIC)), "google-carlito-fonts/Carlito-BoldItalic.ttf", "/carlito/Carlito-BoldItalic.ttf"),
        (CELL_BOLD, paths(candidates(CELL_BOLD)), "liberation-sans-fonts/LiberationSans-Bold.ttf", "/liberation/LiberationSans-Bold.ttf"),
        (SERIF, paths(candidates(SERIF)), "liberation-serif-fonts/LiberationSerif-Regular.ttf", "/liberation/LiberationSerif-Regular.ttf"),
        (MONO, paths(candidates(MONO)), "liberation-mono-fonts/LiberationMono-Regular.ttf", "/dejavu/DejaVuSansMono.ttf"),
        ("thai", paths(thai()), "google-noto-vf/NotoSansThai[wght].ttf", "/NotoSansThai-Regular.ttf"),
        ("hebrew", paths(hebrew()), "google-noto-vf/NotoSansHebrew[wght].ttf", "/NotoSansHebrew-Regular.ttf"),
    ];
    for (role, list, fedora_file, earlier) in &cases {
        let at = list.iter().position(|p| *p == format!("/usr/share/fonts/{fedora_file}"));
        let last_earlier = list.iter().rposition(|p| p.ends_with(earlier));
        assert!(at.is_some(), "{role}: Fedora's {fedora_file} is not a candidate");
        assert!(last_earlier.is_some(), "{role}: no existing {earlier} candidate to compare with");
        assert!(at > last_earlier, "{role}: {fedora_file} must come after every existing {earlier}");
    }
    // Liberation Mono only stands in for DejaVu Sans Mono, wherever that is installed.
    let mono = paths(candidates(MONO));
    let first_liberation = mono.iter().position(|p| p.ends_with("LiberationMono-Regular.ttf"));
    let last_dejavu = mono.iter().rposition(|p| p.ends_with("DejaVuSansMono.ttf"));
    assert!(first_liberation.is_some() && first_liberation > last_dejavu, "Liberation Mono must follow DejaVu Sans Mono: {mono:?}");
    let noto = mono.iter().position(|p| p == "/usr/share/fonts/google-noto-vf/NotoSansMono[wght].ttf");
    assert!(noto.is_some() && noto.unwrap_or(0) + 1 == mono.len(), "Fedora's default Noto Sans Mono must be the last resort: {mono:?}");
}

#[test]
fn page_breaks_stand_out_from_the_grid_in_both_themes() {
    // WCAG 1.4.11 asks 3:1 for graphical objects; the grid stays white in dark mode too.
    for t in [Tokens::light(), Tokens::dark()] {
        let ratio = contrast(t.page_break, t.grid_bg);
        assert!(ratio >= 3.0, "page breaks at {ratio:.2}:1 on the grid (dark: {})", t.dark);
    }
}

#[test]
fn indic_text_is_shaped_not_drawn_letter_by_letter() {
    // epaint shapes each run with harfrust, so with a face in the chain a conjunct is one glyph
    // and a split vowel sign is drawn on both sides of its consonant. Drawn per character, क्ष
    // would show three glyphs (क, a visible virama, ष) and கொ two.
    let ctx = egui::Context::default();
    ctx.set_fonts(font_definitions());
    let mut out = ctx.run_ui(egui::RawInput::default(), |_ui| {});
    out.textures_delta.clear(); // nothing consumes the atlas in a headless test
    let drawn = |text: &str| {
        let galley = ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::BLACK));
        galley.rows.iter().flat_map(|r| r.glyphs.iter()).filter(|g| g.uv_rect.size.x > 0.0).count()
    };
    let has = |script| indic(script).iter().any(|(p, _)| std::path::Path::new(p).exists());
    if has(Indic::Devanagari) {
        assert_eq!(drawn("क्ष"), 1, "क + virama + ष forms the conjunct क्ष");
    }
    if has(Indic::Tamil) {
        // Shaped, the split vowel sign is either drawn on both sides of க (3 glyphs) or ligated with
        // it (1, Nirmala UI); one glyph per code point (2) means no shaping.
        assert_ne!(drawn("கொ"), 2, "the vowel sign ொ is shaped around க");
    }
}

#[test]
fn indic_faces_are_regular_weight() {
    // A family collection's face order is not alphabetical by weight (macOS's Kohinoor Gujarati
    // starts with Bold, Noto Sans Kannada with Thin), so each candidate names its Regular face.
    use skrifa::MetadataProvider;
    let scripts = [
        Indic::Devanagari,
        Indic::Bengali,
        Indic::Gurmukhi,
        Indic::Gujarati,
        Indic::Odia,
        Indic::Tamil,
        Indic::Telugu,
        Indic::Kannada,
        Indic::Malayalam,
    ];
    for script in scripts {
        for (path, index) in indic(script) {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(font) = skrifa::FontRef::from_index(&bytes, index) else { continue };
            let weight = font.attributes().weight.value();
            assert!((350.0..=500.0).contains(&weight), "{script:?}: {path} face {index} has weight {weight}");
        }
    }
}

#[test]
fn indic_faces_reach_fedora_and_flatpak_layouts() {
    // Fedora installs only the variable Noto Sans faces; a Flatpak sees the host's fonts under
    // /run/host. Missing either leaves the interface in tofu boxes there.
    let cases = [
        (Indic::Devanagari, "Devanagari"),
        (Indic::Bengali, "Bengali"),
        (Indic::Gurmukhi, "Gurmukhi"),
        (Indic::Gujarati, "Gujarati"),
        (Indic::Odia, "Oriya"),
        (Indic::Tamil, "Tamil"),
        (Indic::Telugu, "Telugu"),
        (Indic::Kannada, "Kannada"),
        (Indic::Malayalam, "Malayalam"),
    ];
    for (script, noto) in cases {
        let paths: Vec<String> = indic(script).into_iter().map(|(path, _)| path).collect();
        for expected in [
            format!("/usr/share/fonts/google-noto-vf/NotoSans{noto}[wght].ttf"),
            format!("/run/host/fonts/google-noto-vf/NotoSans{noto}[wght].ttf"),
            format!("/run/host/fonts/truetype/noto/NotoSans{noto}-Regular.ttf"),
            format!("/run/host/local-fonts/noto/NotoSans{noto}-Regular.ttf"),
        ] {
            assert!(paths.contains(&expected), "{script:?} doesn't probe {expected}");
        }
    }
}
