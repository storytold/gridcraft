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
                let system = cands.iter().any(|(p, _)| std::path::Path::new(p).exists()) || !elsewhere_on_system(cands).is_empty();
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

#[cfg(all(unix, not(target_os = "macos")))]
fn role_test_dir(tag: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gridcraft-role-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_role_face_outside_the_fixed_folders_is_found_by_its_file_name() {
    use std::collections::BTreeSet;
    let root = role_test_dir("fonts");

    let conf_d = root.join("etc/fonts/conf.d");
    let store_lib = root.join("nix/store/abc-liberation-fonts/share/fonts/truetype");
    let user_carlito = root.join("home/.local/share/fonts/office");
    std::fs::create_dir_all(&conf_d).expect("conf.d");
    std::fs::create_dir_all(&store_lib).expect("store liberation");
    std::fs::create_dir_all(&user_carlito).expect("user carlito");

    std::fs::write(
        root.join("etc/fonts/fonts.conf"),
        "<fontconfig><include ignore_missing=\"yes\">conf.d</include><dir prefix=\"xdg\">fonts</dir></fontconfig>",
    )
    .expect("fonts.conf");
    std::fs::write(conf_d.join("00-nixos-cache.conf"), "<fontconfig><dir>/nix/store/abc-liberation-fonts</dir></fontconfig>")
        .expect("00-nixos-cache.conf");

    let lib_bold = store_lib.join("LiberationSans-Bold.ttf");
    let carlito_bold = user_carlito.join("Carlito-Bold.ttf");
    std::fs::write(&lib_bold, epaint_default_fonts::UBUNTU_LIGHT).expect("write liberation");
    std::fs::write(&carlito_bold, epaint_default_fonts::UBUNTU_LIGHT).expect("write carlito");

    let env =
        craft_font_catalog::FontEnv { os: craft_font_catalog::Os::Unix, root: root.clone(), home: Some(root.join("home")), ..Default::default() };
    let dirs = craft_font_catalog::font_dirs(&env);
    let fixed = candidates(CELL_BOLD);
    let wanted: BTreeSet<&str> = fixed.iter().filter_map(|(p, _)| linux_file_name(p)).collect();
    let found = find_font_files(&dirs, &wanted);
    let elsewhere = found_elsewhere(&fixed, &found);

    let carlito_str = carlito_bold.to_string_lossy().into_owned();
    let lib_str = lib_bold.to_string_lossy().into_owned();
    let carlito_pos = elsewhere.iter().position(|(p, _)| p == &carlito_str);
    let lib_pos = elsewhere.iter().position(|(p, _)| p == &lib_str);
    assert!(carlito_pos.is_some(), "Carlito-Bold.ttf must be found in user fonts: {elsewhere:?}");
    assert!(lib_pos.is_some(), "LiberationSans-Bold.ttf must be found via fontconfig <dir>: {elsewhere:?}");
    assert!(carlito_pos < lib_pos, "Carlito must precede Liberation in CELL_BOLD order: {elsewhere:?}");

    let refs: Vec<(&str, u32)> = elsewhere.iter().map(|(p, i)| (p.as_str(), *i)).collect();
    assert!(try_load(&refs).is_some(), "try_load must load the discovered face");

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn only_the_linux_candidates_are_searched_by_file_name() {
    use std::collections::BTreeSet;
    assert_eq!(linux_file_name("/System/Library/Fonts/Supplemental/Arial.ttf"), None);
    assert_eq!(linux_file_name("C:\\Windows\\Fonts\\arial.ttf"), None);
    assert_eq!(linux_file_name("/usr/share/fonts/truetype/carlito/Carlito-Regular.ttf"), Some("Carlito-Regular.ttf"));

    let root = role_test_dir("linux-only");
    std::fs::create_dir_all(&root).expect("temp dir");
    std::fs::write(root.join("Arial.ttf"), epaint_default_fonts::UBUNTU_LIGHT).expect("write Arial.ttf");

    let fixed = candidates(CELL);
    let wanted: BTreeSet<&str> = fixed.iter().filter_map(|(p, _)| linux_file_name(p)).collect();
    let found = find_font_files(std::slice::from_ref(&root), &wanted);
    let elsewhere = found_elsewhere(&fixed, &found);
    assert!(elsewhere.is_empty(), "macOS/Windows candidate Arial.ttf must not be matched on Linux: {elsewhere:?}");

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_linked_font_folder_is_read_once() {
    use std::collections::BTreeSet;
    use std::os::unix::fs::symlink;
    let root = role_test_dir("symlink");

    let scan_root = root.join("scan");
    let target = root.join("store/pkg/truetype");
    std::fs::create_dir_all(&scan_root).expect("scan root");
    std::fs::create_dir_all(&target).expect("target dir");
    let font = target.join("Carlito-Regular.ttf");
    std::fs::write(&font, epaint_default_fonts::UBUNTU_LIGHT).expect("write font");

    symlink(&target, scan_root.join("linked")).expect("symlink to target");
    symlink(&scan_root, target.join("loop")).expect("symlink cycle back to scan root");

    let wanted = BTreeSet::from(["Carlito-Regular.ttf"]);
    let found = find_font_files(&[scan_root], &wanted);
    let hits = found.get("Carlito-Regular.ttf").map(Vec::as_slice).unwrap_or_default();
    assert_eq!(hits.len(), 1, "symlinked folder must be traversed once despite cycle: {hits:?}");

    // Visiting a directory at the depth limit first must not block a later shallower alias from
    // descending into its children.
    let shallow_root = root.join("shallow-check");
    let mut deep = shallow_root.clone();
    for i in 1..=11 {
        deep = deep.join(format!("a{i:02}"));
    }
    let nested_target = root.join("nested-target");
    let family_dir = nested_target.join("family");
    std::fs::create_dir_all(&deep).expect("deep path");
    std::fs::create_dir_all(&family_dir).expect("family dir");
    std::fs::write(family_dir.join("Carlito-Bold.ttf"), epaint_default_fonts::UBUNTU_LIGHT).expect("write bold");
    symlink(&nested_target, deep.join("deep-link")).expect("deep link");
    symlink(&nested_target, shallow_root.join("z-shallow-link")).expect("shallow link");

    let bold_wanted = BTreeSet::from(["Carlito-Bold.ttf"]);
    let bold_found = find_font_files(&[shallow_root], &bold_wanted);
    assert!(
        bold_found.get("Carlito-Bold.ttf").is_some_and(|v| !v.is_empty()),
        "a shallower alias must still traverse nested subfolders: {bold_found:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn script_faces_outside_the_fixed_folders_are_loaded() {
    use std::collections::BTreeSet;
    let root = role_test_dir("script-fallback");

    let flatpak_thai = root.join("run/host/fonts/truetype");
    let conf_d = root.join("etc/fonts/conf.d");
    let store_dejavu = root.join("nix/store/x-dejavu/share/fonts/truetype");
    std::fs::create_dir_all(&flatpak_thai).expect("flatpak thai");
    std::fs::create_dir_all(&conf_d).expect("conf.d");
    std::fs::create_dir_all(&store_dejavu).expect("store dejavu");

    std::fs::write(root.join("etc/fonts/fonts.conf"), "<fontconfig><include ignore_missing=\"yes\">conf.d</include></fontconfig>")
        .expect("fonts.conf");
    std::fs::write(conf_d.join("00-nixos.conf"), "<fontconfig><dir>/nix/store/x-dejavu</dir></fontconfig>").expect("00-nixos.conf");

    let thai_file = flatpak_thai.join("NotoSansThai-Regular.ttf");
    let dejavu_file = store_dejavu.join("DejaVuSans.ttf");
    let symbols2_file = store_dejavu.join("NotoSansSymbols2-Regular.otf");
    std::fs::write(&thai_file, epaint_default_fonts::UBUNTU_LIGHT).expect("write thai");
    std::fs::write(&dejavu_file, epaint_default_fonts::UBUNTU_LIGHT).expect("write dejavu");
    std::fs::write(&symbols2_file, epaint_default_fonts::UBUNTU_LIGHT).expect("write symbols2");

    let env = craft_font_catalog::FontEnv { os: craft_font_catalog::Os::Unix, root: root.clone(), ..Default::default() };
    let dirs = craft_font_catalog::font_dirs(&env);
    let real_faces = fallback_faces(HanOrder::Chinese);
    let wanted: BTreeSet<&str> = real_faces.iter().flat_map(|(_, cands)| cands.iter()).filter_map(|(p, _)| linux_file_name(p)).collect();

    let found = find_font_files(&dirs, &wanted);
    // Use nonexistent fixed paths so host /usr/share/fonts never masks the discovered paths on CI.
    let synthetic_faces = vec![
        ("sys-thai", vec![("/usr/share/fonts/missing/NotoSansThai-Regular.ttf".into(), 0)]),
        ("sys-hebrew", vec![("/usr/share/fonts/missing/DejaVuSans.ttf".into(), 0)]),
        ("sys-symbols", vec![("/usr/share/fonts/missing/DejaVuSans.ttf".into(), 0)]),
        ("sys-symbols-2", vec![("/usr/share/fonts/missing/NotoSansSymbols2-Regular.otf".into(), 0)]),
    ];
    let with_extra = with_elsewhere(synthetic_faces, |fixed| found_elsewhere(fixed, &found));
    let mut fonts = FontDefinitions::default();
    let loaded = load_faces(&mut fonts, with_extra, Vec::new());

    assert_eq!(loaded, ["sys-thai", "sys-hebrew", "sys-symbols-2"], "shared DejaVuSans.ttf must load once across sys-hebrew and sys-symbols");
    assert!(fonts.font_data.contains_key("sys-thai"));
    assert!(fonts.font_data.contains_key("sys-hebrew"));
    assert!(fonts.font_data.contains_key("sys-symbols-2"));
    assert!(!fonts.font_data.contains_key("sys-symbols"));

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_discovered_cjk_collection_keeps_each_scripts_face() {
    let mut found = std::collections::BTreeMap::new();
    let cjk = "/nix/store/x-cjk/share/fonts/opentype/noto-cjk/NotoSansCJK-Regular.ttc".to_owned();
    found.insert("NotoSansCJK-Regular.ttc".to_owned(), vec![cjk.clone()]);

    assert_eq!(found_elsewhere(&cjk_han_japanese(), &found), vec![(cjk.clone(), 0)]);
    assert_eq!(found_elsewhere(&cjk_han_simplified(), &found), vec![(cjk.clone(), 2)]);
    assert_eq!(found_elsewhere(&cjk_hangul(), &found), vec![(cjk, 1)]);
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
    let has = |script| {
        let cands = indic(script);
        cands.iter().any(|(p, _)| std::path::Path::new(p).exists()) || !elsewhere_on_system(&cands).is_empty()
    };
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
