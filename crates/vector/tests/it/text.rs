//! Text layout foundation tests on the deterministic bundled Ubuntu Light face
//! (epaint_default_fonts 0.37, OFL; dev-dependency only, never shipped).
//! Layout is exercised directly; production rasterize still refuses text (004C wires it).

use std::sync::Arc;

use gridcraft_vector::{
    FaceId, FontRequest, FontResolver, ResolvedFace, TextError, TextHAlign, TextLayout, TextLimits, TextRun, TextVAlign, layout_text,
};

struct OneFace {
    face: ResolvedFace,
}

impl FontResolver for OneFace {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        Some(self.face.clone())
    }
    fn generation(&self) -> u64 {
        7
    }
}

fn resolver() -> OneFace {
    let face = ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false)
        .expect("bundled Ubuntu Light parses");
    OneFace { face }
}

fn run(text: &str) -> TextRun {
    TextRun {
        text: text.into(),
        dx: Vec::new(),
        family: "Ubuntu".into(),
        height: -48.0,
        width: 0.0,
        weight: 400,
        italic: false,
        underline: false,
        strikeout: false,
        charset: 1,
        color: [0, 0, 0, 255],
        background: None,
        h_align: TextHAlign::Left,
        v_align: TextVAlign::Top,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        clip: None,
    }
}

fn layout(run: &TextRun) -> TextLayout {
    layout_text(run, &resolver(), &TextLimits::default()).expect("lays out")
}

#[test]
fn ascii_positions_increase_and_em_is_the_negative_height() {
    let lay = layout(&run("Hello"));
    assert_eq!(lay.em, 48.0, "negative LOGFONT height is the em size");
    assert!(lay.glyphs.len() >= 4, "{} glyphs", lay.glyphs.len());
    assert!(lay.width > lay.em, "width {} em {}", lay.width, lay.em);
    for w in lay.glyphs.windows(2) {
        assert!(w[1].origin.0 >= w[0].origin.0, "origins increase: {:?} then {:?}", w[0].origin, w[1].origin);
    }
    assert!(lay.baseline > 0.0, "Top alignment puts the baseline below the origin by the ascent");
}

#[test]
fn cyrillic_text_shapes_without_missing_glyphs() {
    let text = "Привет, мир!";
    let lay = layout(&run(text));
    let non_space: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    for g in &lay.glyphs {
        let ch = text[non_space[g.cluster]..].chars().next().unwrap();
        if ch != ' ' {
            assert_ne!(g.glyph_id, 0, "Ubuntu Light has Cyrillic: {ch:?} must not be .notdef");
        }
    }
    assert!(lay.width > 0.0);
}

#[test]
fn explicit_dx_places_clusters_and_mismatched_dx_is_ignored() {
    let mut r = run("ABC");
    r.dx = vec![100.0, 10.0, 10.0];
    let lay = layout(&r);
    let at = |ci: usize| lay.glyphs.iter().filter(|g| g.cluster == ci).map(|g| g.origin.0).fold(f64::MAX, f64::min);
    assert!((at(1) - 100.0).abs() <= 2.0, "second cluster at cumulated dx[0]=100, got {}", at(1));
    assert!((at(2) - 110.0).abs() <= 2.0, "third at 110, got {}", at(2));
    assert!((lay.width - 120.0).abs() <= 0.01, "width is the dx total, got {}", lay.width);

    let mut bad = run("ABC");
    bad.dx = vec![1000.0];
    let lay = layout(&bad);
    assert!(lay.width < 1000.0, "a short dx array is ignored, width {}", lay.width);
}

#[test]
fn zero_and_negative_dx_are_kept() {
    let mut r = run("ABC");
    r.dx = vec![50.0, -20.0, 30.0];
    let lay = layout(&r);
    assert!((lay.width - 60.0).abs() <= 0.01, "signed total, got {}", lay.width);
    let xs: Vec<f64> =
        [0, 1, 2].iter().map(|&ci| lay.glyphs.iter().filter(|g| g.cluster == ci).map(|g| g.origin.0).fold(f64::MAX, f64::min)).collect();
    assert!((xs[1] - 50.0).abs() <= 2.0 && (xs[2] - 30.0).abs() <= 2.0, "backward step kept: {xs:?}");
    let mut z = run("AB");
    z.dx = vec![0.0, 40.0];
    let lay = layout(&z);
    assert!((lay.width - 40.0).abs() <= 0.01);
}

#[test]
fn combining_mark_keeps_its_cluster() {
    let lay = layout(&run("e\u{301}x"));
    assert!(!lay.glyphs.is_empty());
    assert!(lay.glyphs.iter().all(|g| g.cluster <= 2));
    assert!(lay.width > 0.0);
}

#[test]
fn surrogate_pair_is_one_character_with_its_own_cluster() {
    // "A" + U+1F600 (one scalar, four UTF-8 bytes) + "B": three characters.
    let lay = layout(&run("A\u{1F600}B"));
    let clusters: Vec<usize> = lay.glyphs.iter().map(|g| g.cluster).collect();
    assert!(clusters.contains(&1), "the emoji character has glyphs: {clusters:?}");
    assert!(clusters.contains(&2), "B after it has glyphs: {clusters:?}");
    for w in lay.glyphs.windows(2) {
        assert!(w[1].origin.0 >= w[0].origin.0 - 0.01);
    }
}

#[test]
fn alignment_shifts_the_whole_run() {
    let base = layout(&run("-aligned-"));
    let mut c = run("-aligned-");
    c.h_align = TextHAlign::Center;
    let centered = layout(&c);
    let mut r = run("aligned");
    r.text = "aligned".into();
    r.h_align = TextHAlign::Right;
    let right = layout(&r);
    let first = |l: &TextLayout| l.glyphs.first().map(|g| g.origin.0).unwrap_or(0.0);
    assert!((first(&base)).abs() <= 2.0, "left starts at the origin (plus shaping offset), got {}", first(&base));
    assert!((first(&centered) + centered.width / 2.0).abs() <= 2.0 + first(&base).abs(), "centered starts at -width/2");
    let right_run = layout(&run("aligned"));
    assert!((first(&right) + right.width).abs() <= 2.0 + first(&right_run).abs(), "right ends at the origin");

    let mut b = run("aligned");
    b.v_align = TextVAlign::Baseline;
    assert_eq!(layout(&b).baseline, 0.0);
    let mut bo = run("aligned");
    bo.v_align = TextVAlign::Bottom;
    assert!(layout(&bo).baseline < 0.0, "bottom alignment lifts the baseline above the origin");
}

#[test]
fn height_semantics_positive_is_cell_height() {
    let face = resolver().face;
    let mut pos = run("X");
    pos.height = 96.0;
    let lay = layout(&pos);
    let expected = 96.0 * face.upem / (face.ascent + face.descent);
    assert!((lay.em - expected).abs() <= 0.01, "positive height scales by upem/cell: em {} expected {}", lay.em, expected);
    let mut zero = run("X");
    zero.height = 0.0;
    assert_eq!(layout(&zero).em, 16.0, "height 0 is the documented default 16");
}

#[test]
fn background_cell_and_decorations_have_text_space_geometry() {
    let mut r = run("Ag");
    r.background = Some([255, 235, 150, 255]);
    r.underline = true;
    r.strikeout = true;
    let lay = layout(&r);
    let cell = lay.background_rect.expect("opaque background has a cell");
    assert!(cell[0] <= 2.0 && cell[2] >= lay.width - 2.0, "cell spans the run: {cell:?} width {}", lay.width);
    assert!(cell[1] < lay.baseline && lay.baseline < cell[3], "cell straddles the baseline: {cell:?} baseline {}", lay.baseline);
    let under = lay.decorations.iter().find(|d| d.kind == gridcraft_vector::DecorationKind::Underline).expect("underline");
    let strike = lay.decorations.iter().find(|d| d.kind == gridcraft_vector::DecorationKind::Strikeout).expect("strikeout");
    let uc = (under.rect[1] + under.rect[3]) / 2.0;
    let sc = (strike.rect[1] + strike.rect[3]) / 2.0;
    assert!(uc > lay.baseline, "underline sits below the baseline in y-down text space: center {uc} baseline {}", lay.baseline);
    assert!(sc < lay.baseline, "strikeout sits above the baseline: center {sc}");
}

#[test]
fn font_width_stretches_advances() {
    let face = resolver().face;
    let Some(avg) = face.avg_char_width else {
        return; // the bundled face states no average width; nothing to stretch by
    };
    let k = 48.0 / face.upem;
    let plain = layout(&run("WWWW"));
    let mut wide = run("WWWW");
    wide.width = (avg * k * 2.0) as f32;
    let stretched = layout(&wide);
    assert!((stretched.width / plain.width - 2.0).abs() <= 0.05, "width {} vs plain {}", stretched.width, plain.width);
}

#[test]
fn limits_and_bad_fonts_are_errors_not_panics() {
    let tight = TextLimits { max_chars_per_run: 2, ..TextLimits::default() };
    assert!(matches!(layout_text(&run("ABC"), &resolver(), &tight), Err(TextError::TooManyChars)));

    struct NoFont;
    impl FontResolver for NoFont {
        fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
            None
        }
    }
    assert!(matches!(layout_text(&run("ABC"), &NoFont, &TextLimits::default()), Err(TextError::NoFont(_))));

    let bogus = ResolvedFace {
        id: FaceId(9),
        data: Arc::from([0u8; 37].as_slice()),
        index: 0,
        variations: Arc::default(),
        upem: 1000.0,
        ascent: 800.0,
        descent: 200.0,
        avg_char_width: None,
        weight: 400.0,
        italic: false,
        substituted: false,
        underline: None,
        strikeout: None,
    };
    struct Bogus(ResolvedFace);
    impl FontResolver for Bogus {
        fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
            Some(self.0.clone())
        }
    }
    assert!(matches!(layout_text(&run("ABC"), &Bogus(bogus), &TextLimits::default()), Err(TextError::InvalidFont)));
    assert!(ResolvedFace::from_bytes(FaceId(9), Arc::from([0u8; 37].as_slice()), 0, Arc::default(), 400.0, false).is_err());
}

fn hack_face() -> ResolvedFace {
    ResolvedFace::from_bytes(FaceId(2), Arc::from(epaint_default_fonts::HACK_REGULAR), 0, Arc::default(), 400.0, false).expect("Hack parses")
}

struct PrimaryFallback {
    primary: ResolvedFace,
    fallback: ResolvedFace,
}

impl FontResolver for PrimaryFallback {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        Some(self.primary.clone())
    }
    fn fallback_for(&self, _ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        (!exclude.contains(&self.fallback.id)).then(|| self.fallback.clone())
    }
}

/// 004D-R1 §F002: the old per-scalar missing check split ligatures and combining
/// sequences (the second scalar has no glyph starting at its own byte). Fallback must
/// operate on whole shaped clusters.
#[test]
fn ligature_and_combining_clusters_are_not_split() {
    let resolver = PrimaryFallback { primary: resolver().face.clone(), fallback: hack_face() };
    let lig = layout_text(&run("fi"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lig.glyphs.len(), 1, "fi ligature stays one glyph: {:?}", lig.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>());
    assert_eq!(lig.glyphs[0].cluster, 0);
    assert_eq!(lig.fallback_faces, 0, "no fallback for a covered ligature cluster");
    let comb = layout_text(&run("e\u{301}"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(comb.glyphs.len(), 1, "e + combining acute composes in Ubuntu: {:?}", comb.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>());
    assert_eq!(comb.missing_glyphs, 0);
}

#[test]
fn nfc_and_nfd_forms_agree() {
    let composed = layout(&run("é"));
    let decomposed = layout(&run("e\u{301}"));
    assert_eq!(composed.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>(), decomposed.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>());
    assert!((composed.width - decomposed.width).abs() <= 0.01, "{} vs {}", composed.width, decomposed.width);
    let ring_nfc = layout(&run("Å"));
    let ring_nfd = layout(&run("A\u{30a}"));
    assert_eq!(ring_nfc.width, ring_nfd.width);
}

#[test]
fn partially_missing_cluster_falls_back_as_a_whole() {
    // Hack lacks the ﬁ ligature char (U+FB01); Ubuntu has it (gid 428). The whole
    // grapheme must come from the fallback face, unsplit.
    let ubuntu = resolver().face.clone();
    let resolver = PrimaryFallback { primary: hack_face(), fallback: ubuntu.clone() };
    let lay = layout_text(&run("aﬁb"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.glyphs.len(), 3, "a, ﬁ, b: {:?}", lay.glyphs.iter().map(|g| (g.face, g.glyph_id)).collect::<Vec<_>>());
    let lig = lay.glyphs.iter().find(|g| g.cluster == 1).expect("ligature glyph");
    assert_eq!(lig.face, ubuntu.id);
    assert_eq!(lig.glyph_id, 428);
    assert_eq!(lay.fallback_faces, 1);
    assert_eq!(lay.missing_glyphs, 0);
}

/// GC-EMF-011B CR-006: the fallback ligature's advance and the following
/// glyph's origin use the fallback face's own UPEM (Ubuntu 1000), not the
/// primary's (Hack 2048). Relations against single-face layouts of the
/// same strings at the same em size, so no exact values are pinned.
#[test]
fn fallback_glyph_advance_uses_its_own_upem() {
    let ubuntu = resolver().face.clone();
    let hack = hack_face();
    let mixed_resolver = PrimaryFallback { primary: hack.clone(), fallback: ubuntu.clone() };
    let mixed = layout_text(&run("aﬁb"), &mixed_resolver, &TextLimits::default()).expect("lays out");
    let origin = |lay: &TextLayout, ci: usize| lay.glyphs.iter().find(|g| g.cluster == ci).map(|g| g.origin.0).expect("glyph");
    let hack_a = layout_text(&run("a"), &OneFace { face: hack.clone() }, &TextLimits::default()).expect("lays out");
    let ubuntu_lig = layout_text(&run("ﬁ"), &OneFace { face: ubuntu.clone() }, &TextLimits::default()).expect("lays out");
    let hack_b = layout_text(&run("b"), &OneFace { face: hack }, &TextLimits::default()).expect("lays out");
    let eps = 1e-6_f64.max(mixed.width * 1e-9);
    assert!((origin(&mixed, 1) - hack_a.width).abs() <= eps, "ligature starts after Hack 'a': {} vs {}", origin(&mixed, 1), hack_a.width);
    let lig_advance = origin(&mixed, 2) - origin(&mixed, 1);
    assert!(
        (lig_advance - ubuntu_lig.width).abs() <= eps,
        "ligature advance uses Ubuntu UPEM: {lig_advance} vs {} (half would be the primary-upem bug)",
        ubuntu_lig.width
    );
    let total = hack_a.width + ubuntu_lig.width + hack_b.width;
    assert!((mixed.width - total).abs() <= eps, "mixed width {} vs sum {total}", mixed.width);
}

#[test]
fn partially_missing_combining_cluster_is_not_split_or_hidden() {
    // Neither Ubuntu nor Hack has U+0313: shaping yields base glyph + gid0 mark in one
    // cluster. The cluster must stay intact (both glyphs, primary face) and count missing.
    let resolver = PrimaryFallback { primary: hack_face(), fallback: resolver().face.clone() };
    let lay = layout_text(&run("a\u{313}"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.glyphs.len(), 2, "base + .notdef mark, unsplit: {:?}", lay.glyphs.iter().map(|g| g.glyph_id).collect::<Vec<_>>());
    assert!(lay.glyphs.iter().all(|g| g.cluster == 0), "one cluster");
    assert_eq!(lay.missing_glyphs, 1);
    assert_eq!(lay.fallback_faces, 0, "fallback did not cover it, so it was not used");
}

#[test]
fn unresolvable_glyph_is_counted_missing_and_kept() {
    let resolver = PrimaryFallback { primary: resolver().face.clone(), fallback: hack_face() };
    let lay = layout_text(&run("A\u{1F600}B"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.missing_glyphs, 1, "emoji has no glyph in either face");
    let emoji = lay.glyphs.iter().find(|g| g.cluster == 1).expect("emoji cluster placed as .notdef");
    assert_eq!(emoji.glyph_id, 0);
    assert!(lay.glyphs.iter().filter(|g| g.cluster == 0).all(|g| g.glyph_id != 0));
    assert!(lay.glyphs.iter().filter(|g| g.cluster == 2).all(|g| g.glyph_id != 0));
}

#[test]
fn dx_mismatch_is_reported_not_silent() {
    let mut r = run("ABC");
    r.dx = vec![1000.0];
    let lay = layout(&r);
    assert!(lay.dx_ignored, "short dx array is reported");
    let mut ok = run("ABC");
    ok.dx = vec![10.0, 10.0, 10.0];
    assert!(!layout(&ok).dx_ignored);
}

#[test]
fn generation_is_reported_for_cache_invalidation() {
    assert_eq!(resolver().generation(), 7);
}
