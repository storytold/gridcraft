//! GC-EMF-004E hardening: whole-grapheme fallback search (§3), adversarial font/text
//! inputs (§4), cumulative TextBudget boundaries (§5) and the diagnostics contract
//! (§7) on the deterministic bundled faces (epaint Ubuntu Light / Hack, OFL).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use gridcraft_vector::{
    FaceId, FontRequest, FontResolver, RasterSize, RenderLimits, ResolvedFace, TextBudget, TextError, TextHAlign, TextLimits, TextRun, TextVAlign,
    layout_text, layout_text_budgeted, parse, rasterize_with_fonts_detailed,
};

use crate::support::{TEXT_LATIN, TEXT_MISSING_GLYPH};

fn ubuntu() -> ResolvedFace {
    ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false).expect("Ubuntu parses")
}

fn hack() -> ResolvedFace {
    ResolvedFace::from_bytes(FaceId(2), Arc::from(epaint_default_fonts::HACK_REGULAR), 0, Arc::default(), 400.0, false).expect("Hack parses")
}

/// Same font bytes under a different id: the same coverage class, a distinct face
/// for budget and candidate-order purposes.
fn with_id(face: &ResolvedFace, id: u64) -> ResolvedFace {
    let mut f = face.clone();
    f.id = FaceId(id);
    f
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

/// Primary face plus an ordered fallback candidate list. No glyph check of its own:
/// production resolvers glyph-check the first character; here the shaping coverage
/// check in layout is what accepts or rejects a candidate.
struct Chain {
    primary: ResolvedFace,
    candidates: Vec<ResolvedFace>,
    fallback_calls: AtomicUsize,
}

impl Chain {
    fn new(primary: ResolvedFace, candidates: Vec<ResolvedFace>) -> Self {
        Self { primary, candidates, fallback_calls: AtomicUsize::new(0) }
    }
}

impl FontResolver for Chain {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        Some(self.primary.clone())
    }
    fn fallback_for(&self, _ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        self.fallback_calls.fetch_add(1, Ordering::Relaxed);
        self.candidates.iter().find(|f| !exclude.contains(&f.id)).cloned()
    }
}

struct One(ResolvedFace);

impl FontResolver for One {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        Some(self.0.clone())
    }
}

// ---------------------------------------------------------------- §3 fallback search

/// §3 core scenario, on measured coverage: Hack has `a` but not U+0307 (a + combining
/// dot above shapes to base + .notdef); Ubuntu covers the whole grapheme. The first
/// fallback candidate is a second Hack-coverage face (base yes, mark no); only the
/// bounded search reaches Ubuntu.
#[test]
fn fallback_search_reaches_face_covering_whole_grapheme() {
    let (ubuntu_f, hack_f) = (ubuntu(), hack());
    // Premise, measured: the primary alone misses the mark.
    let alone = layout_text(&run("a\u{307}"), &One(hack_f.clone()), &TextLimits::default()).expect("lays out");
    assert_eq!(alone.missing_glyphs, 1, "premise: Hack lacks U+0307 over a");
    assert_eq!(alone.glyphs.len(), 2, "base + .notdef mark, unsplit");

    let resolver = Chain::new(hack_f.clone(), vec![with_id(&hack_f, 3), ubuntu_f.clone()]);
    let lay = layout_text(&run("a\u{307}"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.missing_glyphs, 0, "the covering candidate was found");
    assert_eq!(lay.fallback_faces, 1);
    assert!(
        !lay.glyphs.is_empty() && lay.glyphs.iter().all(|g| g.face == ubuntu_f.id && g.glyph_id != 0),
        "whole grapheme from Ubuntu: {:?}",
        lay.glyphs
    );
}

#[test]
fn fallback_search_is_bounded_and_never_accepts_partial_coverage() {
    let hack_f = hack();
    // Six base-only candidates ahead of the covering face: the search bound (4
    // candidates) stops before Ubuntu, and no partial candidate is accepted.
    let mut candidates: Vec<ResolvedFace> = (10..16).map(|id| with_id(&hack_f, id)).collect();
    candidates.push(ubuntu());
    let resolver = Chain::new(hack_f.clone(), candidates);
    let lay = layout_text(&run("a\u{307}"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.missing_glyphs, 1);
    assert_eq!(lay.fallback_faces, 0, "no partial candidate was used");
    assert!(lay.glyphs.iter().all(|g| g.face == hack_f.id), "primary glyphs kept whole: {:?}", lay.glyphs);
    assert_eq!(resolver.fallback_calls.load(Ordering::Relaxed), 4, "first choice + 3 alternatives, then the bound stops the search");
}

#[test]
fn fallback_segment_of_two_graphemes_is_replaced_together() {
    let (ubuntu_f, hack_f) = (ubuntu(), hack());
    let resolver = Chain::new(hack_f.clone(), vec![with_id(&hack_f, 3), ubuntu_f.clone()]);
    let lay = layout_text(&run("a\u{307}a\u{307}"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.missing_glyphs, 0);
    assert_eq!(lay.glyphs.len(), 2);
    assert!(lay.glyphs.iter().all(|g| g.face == ubuntu_f.id));
}

#[test]
fn fallback_mixed_run_keeps_primary_glyphs_outside_the_replaced_grapheme() {
    let (ubuntu_f, hack_f) = (ubuntu(), hack());
    let resolver = Chain::new(hack_f.clone(), vec![with_id(&hack_f, 3), ubuntu_f.clone()]);
    let lay = layout_text(&run("fia\u{307}"), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.missing_glyphs, 0);
    let at = |cluster: usize| lay.glyphs.iter().find(|g| g.cluster == cluster).expect("glyph");
    assert_eq!(at(0).face, hack_f.id, "f stays primary");
    assert_eq!(at(1).face, hack_f.id, "i stays primary");
    assert_eq!(at(2).face, ubuntu_f.id, "only the missing grapheme moved");
}

#[test]
fn zwj_sequence_is_one_cluster_and_never_split() {
    let resolver = Chain::new(ubuntu(), vec![hack()]);
    let lay = layout_text(&run("\u{1F469}\u{200D}\u{1F4BB}x"), &resolver, &TextLimits::default()).expect("lays out");
    assert!(lay.glyphs.iter().filter(|g| g.cluster == 0).count() >= 1, "the ZWJ sequence has glyphs");
    assert!(lay.glyphs.iter().all(|g| g.cluster == 0 || g.cluster == 3), "the sequence is never split across clusters: {:?}", lay.glyphs);
    assert!(lay.missing_glyphs >= 1, "no face has the emoji: counted, not hidden");
    assert_eq!(lay.fallback_faces, 0);
}

#[test]
fn variation_selectors_and_joiners_alone_are_not_missing() {
    for text in ["a\u{FE0F}", "\u{FE0F}", "\u{200D}x", "x\u{200D}"] {
        let lay = layout_text(&run(text), &One(ubuntu()), &TextLimits::default()).expect("lays out");
        assert_eq!(lay.missing_glyphs, 0, "{text:?}: default-ignorables are not lost text");
    }
}

// ---------------------------------------------------------------- §4 adversarial inputs

#[test]
fn empty_truncated_and_bad_index_font_data_error_without_panic() {
    assert!(ResolvedFace::from_bytes(FaceId(9), Arc::from(Vec::<u8>::new()), 0, Arc::default(), 400.0, false).is_err(), "empty data");
    assert!(ResolvedFace::from_bytes(FaceId(9), Arc::from([0u8; 37].as_slice()), 0, Arc::default(), 400.0, false).is_err(), "zeroes");
    let bytes = epaint_default_fonts::UBUNTU_LIGHT;
    for cut in [64usize, 512, 4096] {
        let truncated: Arc<[u8]> = Arc::from(&bytes[..cut]);
        assert!(ResolvedFace::from_bytes(FaceId(9), truncated, 0, Arc::default(), 400.0, false).is_err(), "truncated at {cut}");
    }
    assert!(ResolvedFace::from_bytes(FaceId(9), Arc::from(bytes), 999, Arc::default(), 400.0, false).is_err(), "collection index past the end");
    assert!(ResolvedFace::from_bytes(FaceId(9), Arc::from(bytes), 1, Arc::default(), 400.0, false).is_err(), "TTF has no face 1");
}

#[test]
fn corrupted_glyf_offset_never_panics() {
    let mut data = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
    let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut glyf_entry = None;
    for i in 0..num_tables {
        let at = 12 + i * 16;
        if &data[at..at + 4] == b"glyf" {
            glyf_entry = Some(at);
        }
    }
    let Some(at) = glyf_entry else { return };
    data[at + 8..at + 12].copy_from_slice(&0xFFFF_F000u32.to_be_bytes());
    match ResolvedFace::from_bytes(FaceId(9), Arc::from(data), 0, Arc::default(), 400.0, false) {
        Err(_) => {}
        Ok(face) => {
            // The header parses but outlines cannot: layout must degrade, not panic.
            match layout_text(&run("Ag\u{1F600}"), &One(face), &TextLimits::default()) {
                Err(_) => {}
                Ok(lay) => assert!(lay.skipped_glyphs > 0 || lay.missing_glyphs > 0, "corruption is visible in diagnostics: {lay:?}"),
            }
        }
    }
}

#[test]
fn absurd_variations_never_panic() {
    let variations: Arc<[(u32, f32)]> = Arc::from([(0x7767_7574, f32::INFINITY), (0x4141_4141, f32::NAN), (0x7777_7777, -1.0e30)]);
    if let Ok(face) = ResolvedFace::from_bytes(FaceId(9), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, variations, 400.0, false) {
        let _ = layout_text(&run("Ag"), &One(face), &TextLimits::default());
    }
}

#[test]
fn long_combining_sequences_are_bounded() {
    let text = format!("e{}", "\u{301}".repeat(2000));
    let lay = layout_text(&run(&text), &One(ubuntu()), &TextLimits::default()).expect("2000-char combining sequence lays out");
    assert!(lay.glyphs.len() <= 2001, "glyphs bounded by characters: {}", lay.glyphs.len());
    assert!(lay.width.is_finite());
    let too_long = format!("e{}", "\u{301}".repeat(20_000));
    assert!(matches!(layout_text(&run(&too_long), &One(ubuntu()), &TextLimits::default()), Err(TextError::TooManyChars)));
}

#[test]
fn repeated_missing_characters_spend_one_fallback_attempt_each() {
    // 40 distinct emoji (none in Ubuntu), each twice: fallback attempts are cached
    // per first character, missing glyphs are counted per placement.
    let distinct: Vec<char> = (0..40).map(|i| char::from_u32(0x1F600 + i).expect("scalar")).collect();
    let mut text = String::new();
    for ch in &distinct {
        text.push(*ch);
    }
    for ch in &distinct {
        text.push(*ch);
    }
    let resolver = Chain::new(ubuntu(), Vec::new());
    let lay = layout_text(&run(&text), &resolver, &TextLimits::default()).expect("lays out");
    assert_eq!(lay.missing_glyphs, 80, "every placement counted");
    assert_eq!(resolver.fallback_calls.load(Ordering::Relaxed), 40, "one lookup per distinct missing character");
}

#[test]
fn extreme_geometry_is_an_error_or_finite_layout_never_a_panic() {
    let mut nan_t = run("ABC");
    nan_t.transform = [f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0];
    assert!(matches!(layout_text(&nan_t, &One(ubuntu()), &TextLimits::default()), Err(TextError::InvalidTransform)));
    let mut inf_t = run("ABC");
    inf_t.transform = [1.0, 0.0, 0.0, f64::INFINITY, 0.0, 0.0];
    assert!(matches!(layout_text(&inf_t, &One(ubuntu()), &TextLimits::default()), Err(TextError::InvalidTransform)));

    let mut huge_dx = run("ABC");
    huge_dx.dx = vec![f32::MAX; 3];
    let lay = layout_text(&huge_dx, &One(ubuntu()), &TextLimits::default()).expect("finite extremes lay out");
    assert!(!lay.dx_ignored && lay.width.is_finite() && lay.width > 0.0, "width {}", lay.width);

    for height in [f32::MIN, f32::MAX, -1.0e38, 1.0e38] {
        let mut r = run("Ag");
        r.height = height;
        if let Ok(lay) = layout_text(&r, &One(ubuntu()), &TextLimits::default()) {
            assert!(lay.em > 0.0 && lay.em.is_finite(), "height {height}: em {}", lay.em);
        }
    }
    let mut wide = run("WWWW");
    wide.width = f32::MAX;
    let lay = layout_text(&wide, &One(ubuntu()), &TextLimits::default()).expect("extreme width clamps, lays out");
    assert!(lay.width.is_finite());
}

// ---------------------------------------------------------------- §5 budget boundaries

fn expect_budget(result: Result<gridcraft_vector::TextLayout, TextError>, reason: &str) {
    match result {
        Err(TextError::Budget { reason: got, .. }) => assert_eq!(got, reason),
        other => panic!("expected Budget {reason:?}, got {other:?}"),
    }
}

#[test]
fn shaping_run_budget_boundary() {
    let limits = TextLimits { max_shaping_runs: 2, ..TextLimits::default() };
    let mut budget = TextBudget::new();
    for _ in 0..2 {
        layout_text_budgeted(&run("AB"), &One(ubuntu()), &limits, &mut budget).expect("within budget");
    }
    expect_budget(layout_text_budgeted(&run("AB"), &One(ubuntu()), &limits, &mut budget), "shaping runs");
}

#[test]
fn resolver_call_budget_boundary_counts_primary_and_fallback() {
    let limits = TextLimits { max_resolver_calls: 2, ..TextLimits::default() };
    let mut budget = TextBudget::new();
    for _ in 0..2 {
        layout_text_budgeted(&run("AB"), &One(ubuntu()), &limits, &mut budget).expect("within budget");
    }
    expect_budget(layout_text_budgeted(&run("AB"), &One(ubuntu()), &limits, &mut budget), "resolver calls");

    // One run with a missing glyph spends resolve + fallback = 2 calls.
    let tight = TextLimits { max_resolver_calls: 1, ..TextLimits::default() };
    expect_budget(layout_text(&run("A\u{1F600}"), &Chain::new(ubuntu(), Vec::new()), &tight), "resolver calls");
    let exact = TextLimits { max_resolver_calls: 2, ..TextLimits::default() };
    let lay = layout_text(&run("A\u{1F600}"), &Chain::new(ubuntu(), Vec::new()), &exact).expect("exactly at the limit");
    assert_eq!(lay.missing_glyphs, 1);
}

#[test]
fn fallback_attempt_budget_boundary_and_cache() {
    let limits = TextLimits { max_fallback_attempts: 1, ..TextLimits::default() };
    expect_budget(layout_text(&run("\u{1F600}\u{1F601}"), &Chain::new(ubuntu(), Vec::new()), &limits), "fallback attempts");
    let lay = layout_text(&run("\u{1F600}\u{1F600}"), &Chain::new(ubuntu(), Vec::new()), &limits).expect("cached repeat spends nothing");
    assert_eq!(lay.missing_glyphs, 2);
}

struct IncrementingIds {
    next: AtomicUsize,
    data: ResolvedFace,
}

impl FontResolver for IncrementingIds {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) as u64 + 100;
        Some(with_id(&self.data, id))
    }
}

#[test]
fn faces_budget_boundary_counts_distinct_ids_only() {
    let limits = TextLimits { max_faces: 2, ..TextLimits::default() };
    let resolver = IncrementingIds { next: AtomicUsize::new(0), data: ubuntu() };
    let mut budget = TextBudget::new();
    for _ in 0..2 {
        layout_text_budgeted(&run("A"), &resolver, &limits, &mut budget).expect("within budget");
    }
    expect_budget(layout_text_budgeted(&run("A"), &resolver, &limits, &mut budget), "faces");

    // The same face id three times spends one slot.
    let mut budget = TextBudget::new();
    for _ in 0..3 {
        layout_text_budgeted(&run("A"), &One(ubuntu()), &limits, &mut budget).expect("same face repeats free");
    }
}

/// Faces handed out in order, for multi-run budget tests.
struct SharedQueue(Mutex<VecDeque<ResolvedFace>>);

impl FontResolver for SharedQueue {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        self.0.lock().unwrap().pop_front()
    }
}

#[test]
fn font_byte_budgets_per_face_total_and_shared_allocation() {
    let (ubuntu_f, hack_f) = (ubuntu(), hack());
    let (ub, hk) = (ubuntu_f.data.len(), hack_f.data.len());

    let below = TextLimits { max_font_bytes: ub - 1, ..TextLimits::default() };
    assert!(matches!(layout_text(&run("A"), &One(ubuntu_f.clone()), &below), Err(TextError::FontTooLarge)));
    let at = TextLimits { max_font_bytes: ub, ..TextLimits::default() };
    layout_text(&run("A"), &One(ubuntu_f.clone()), &at).expect("exactly at the per-face limit");

    // Total over distinct allocations: ub + hk - 1 admits the first, rejects the second.
    let total = TextLimits { max_total_font_bytes: ub + hk - 1, ..TextLimits::default() };
    let queue = SharedQueue(Mutex::new(VecDeque::from([ubuntu_f.clone(), hack_f.clone()])));
    let mut budget = TextBudget::new();
    layout_text_budgeted(&run("A"), &queue, &total, &mut budget).expect("first face fits");
    expect_budget(layout_text_budgeted(&run("A"), &queue, &total, &mut budget), "font bytes");

    // A shared allocation (same Arc, new id) counts once.
    let shared = TextLimits { max_total_font_bytes: ub, ..TextLimits::default() };
    let queue = SharedQueue(Mutex::new(VecDeque::from([ubuntu_f.clone(), with_id(&ubuntu_f, 99)])));
    let mut budget = TextBudget::new();
    layout_text_budgeted(&run("A"), &queue, &shared, &mut budget).expect("first face");
    layout_text_budgeted(&run("A"), &queue, &shared, &mut budget).expect("same bytes again are free");
}

#[test]
fn glyph_placement_budget_boundary_is_cumulative() {
    let glyphs = layout_text(&run("AAAA"), &One(ubuntu()), &TextLimits::default()).expect("lays out").glyphs.len();
    assert!(glyphs >= 4, "AAAA glyphs: {glyphs}");
    let below = TextLimits { max_glyphs: glyphs - 1, ..TextLimits::default() };
    expect_budget(layout_text(&run("AAAA"), &One(ubuntu()), &below), "glyph placements");
    let at = TextLimits { max_glyphs: glyphs, ..TextLimits::default() };
    layout_text(&run("AAAA"), &One(ubuntu()), &at).expect("exactly at the placement limit");
}

#[test]
fn outline_element_budget_boundary_and_cumulative_charge() {
    // Smallest element budget that lays out "Ag" (fresh budget each probe):
    // monotonic, so binary search finds limit-1 (fails) and limit (passes).
    let fits = |limit: usize| {
        let limits = TextLimits { max_total_outline_elements: limit, ..TextLimits::default() };
        layout_text(&run("Ag"), &One(ubuntu()), &limits).is_ok()
    };
    let (mut lo, mut hi) = (0usize, 2_000_000usize);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let need = lo;
    assert!(need > 0, "two glyphs charge some elements");
    assert!(fits(need), "at the limit");
    assert!(!fits(need - 1), "one below the limit fails");

    // Cumulative across runs of one picture: the second identical run no longer fits.
    let limits = TextLimits { max_total_outline_elements: need, ..TextLimits::default() };
    let mut budget = TextBudget::new();
    layout_text_budgeted(&run("Ag"), &One(ubuntu()), &limits, &mut budget).expect("first run");
    expect_budget(layout_text_budgeted(&run("Ag"), &One(ubuntu()), &limits, &mut budget), "outline elements");

    // Decorations and a background cell add no element charge.
    let mut decorated = run("Ag");
    decorated.underline = true;
    decorated.strikeout = true;
    decorated.background = Some([255, 235, 150, 255]);
    layout_text(&decorated, &One(ubuntu()), &limits).expect("decorations/background are not outline elements");
}

#[test]
fn oversized_fallback_candidate_is_skipped_not_admitted() {
    let ubuntu_f = ubuntu();
    let mut padded = ubuntu_f.clone();
    padded.id = FaceId(50);
    let mut bytes = ubuntu_f.data.to_vec();
    bytes.resize(bytes.len() + 8192, 0);
    padded.data = Arc::from(bytes);
    let resolver = Chain::new(ubuntu_f.clone(), vec![padded, hack()]);
    let limits = TextLimits { max_font_bytes: ubuntu_f.data.len(), ..TextLimits::default() };
    let lay = layout_text(&run("a\u{313}"), &resolver, &limits).expect("oversized candidate is skipped, layout degrades");
    assert_eq!(lay.fallback_faces, 0);
    assert!(lay.glyphs.iter().all(|g| g.face != FaceId(50)), "the oversized face was never used");
    assert_eq!(lay.missing_glyphs, 1, "the uncoverable mark stays counted");
    assert!(resolver.fallback_calls.load(Ordering::Relaxed) >= 2, "the search continued past the oversized candidate");
}

// ---------------------------------------------------------------- §7 diagnostics surface

#[test]
fn substituted_primary_is_reported_but_not_a_loss() {
    let mut face = ubuntu();
    face.substituted = true;
    let parsed = parse(TEXT_LATIN, &RenderLimits::default()).expect("parses");
    let (_raster, diag) =
        rasterize_with_fonts_detailed(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &One(face), &TextLimits::default())
            .expect("renders");
    assert!(diag.substituted_runs >= 1, "substitution is reported: {diag:?}");
    assert_eq!(diag.missing_glyphs, 0);
    assert_eq!(diag.skipped_glyphs, 0);
    assert!(!diag.has_loss(), "compatible substitution alone is not degraded text");
}

/// GC-EMF-008-R1 §6: the first-choice fallback cache is bounded in held
/// font *bytes* (distinct allocations), not only in entries. With the
/// per-face byte cap at the primary face's size, Ubuntu-sized candidates
/// (larger) are never retained — every repeated character asks the resolver
/// again — while under the default cap they are cached after the first ask.
/// The primary here is Hack (309408 B), the candidates Ubuntu (361676 B).
#[test]
fn fallback_cache_is_byte_bounded_not_only_entry_bounded() {
    struct DistinctAllocs {
        primary: ResolvedFace,
        calls: AtomicUsize,
    }
    impl FontResolver for DistinctAllocs {
        fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
            Some(self.primary.clone())
        }
        fn fallback_for(&self, _ch: char, _exclude: &[FaceId]) -> Option<ResolvedFace> {
            // A fresh allocation and face id on every call: nothing is shared
            // between candidates beyond the font bytes themselves.
            let n = self.calls.fetch_add(1, Ordering::Relaxed) as u64;
            let bytes: Arc<[u8]> = Arc::from(epaint_default_fonts::UBUNTU_LIGHT.to_vec());
            ResolvedFace::from_bytes(FaceId(100 + n), bytes, 0, Arc::default(), 300.0, false).ok()
        }
    }
    let hack_f = hack();
    // Eight distinct graphemes the primary lacks, each twice in one run.
    let text = "😀😁😂🤣😊😍😎🤔".repeat(2);
    let run_default = DistinctAllocs { primary: hack_f.clone(), calls: AtomicUsize::new(0) };
    let lay = layout_text(&run(&text), &run_default, &TextLimits::default()).expect("lays out");
    assert!(lay.missing_glyphs > 0, "premise: the emoji are missing in both faces");
    let default_calls = run_default.calls.load(Ordering::Relaxed);

    let capped = DistinctAllocs { primary: hack_f.clone(), calls: AtomicUsize::new(0) };
    let limits = TextLimits { max_font_bytes: hack_f.data.len(), ..TextLimits::default() };
    let lay = layout_text(&run(&text), &capped, &limits).expect("lays out");
    assert!(lay.missing_glyphs > 0);
    let capped_calls = capped.calls.load(Ordering::Relaxed);
    assert!(
        capped_calls >= default_calls + 16,
        "oversized candidates are not retained by the byte-bounded cache: capped={capped_calls} default={default_calls}"
    );
}

#[test]
fn missing_glyphs_survive_into_render_diagnostics() {
    let parsed = parse(TEXT_MISSING_GLYPH, &RenderLimits::default()).expect("parses");
    let (_raster, diag) =
        rasterize_with_fonts_detailed(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &One(ubuntu()), &TextLimits::default())
            .expect("renders");
    assert!(diag.missing_glyphs >= 1, "missing glyphs reach the caller: {diag:?}");
    assert!(diag.has_loss());
    // The budget error for an over-limit picture is a TextLimit, never a silent raster.
    let tight = TextLimits { max_glyphs: 1, ..TextLimits::default() };
    let err = rasterize_with_fonts_detailed(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &One(ubuntu()), &tight);
    assert!(matches!(err, Err(gridcraft_vector::MetafileError::TextLimit { .. })), "budget failure is an error: {err:?}");
}

// ---------------------------------------------------------------- GC-EMF-011B package B

/// CR-004: a face rejected by the shared budget is not recorded; retrying
/// with the same budget and face fails again instead of slipping through.
#[test]
fn rejected_face_retry_still_fails() {
    let by_bytes = TextLimits { max_font_bytes: usize::MAX, max_total_font_bytes: 0, ..TextLimits::default() };
    let mut budget = TextBudget::new();
    expect_budget(layout_text_budgeted(&run("A"), &One(ubuntu()), &by_bytes, &mut budget), "font bytes");
    expect_budget(layout_text_budgeted(&run("A"), &One(ubuntu()), &by_bytes, &mut budget), "font bytes");

    let by_faces = TextLimits { max_faces: 0, ..TextLimits::default() };
    let mut budget = TextBudget::new();
    expect_budget(layout_text_budgeted(&run("A"), &One(ubuntu()), &by_faces, &mut budget), "faces");
    expect_budget(layout_text_budgeted(&run("A"), &One(ubuntu()), &by_faces, &mut budget), "faces");
}

/// CR-017: a resolver that allocates a fresh buffer per call and drops it
/// must still have every distinct face's bytes counted against the shared
/// budget — the retained allocation cannot be recycled into a false hit.
struct DroppingAllocator {
    template: ResolvedFace,
    next: AtomicUsize,
}

impl FontResolver for DroppingAllocator {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) as u64 + 1000;
        // A fresh allocation copied from the template bytes; the template
        // Arc itself is never handed out, so nothing keeps this alive
        // except the budget after admission.
        let data: Arc<[u8]> = Arc::from(&self.template.data[..]);
        let mut face = with_id(&self.template, id);
        face.data = data;
        Some(face)
    }
}

#[test]
fn dropped_font_allocations_still_count() {
    let template = ubuntu();
    let len = template.data.len();
    let limits = TextLimits { max_total_font_bytes: len, max_font_bytes: len, ..TextLimits::default() };
    let resolver = DroppingAllocator { template, next: AtomicUsize::new(0) };
    let mut budget = TextBudget::new();
    layout_text_budgeted(&run("A"), &resolver, &limits, &mut budget).expect("first fresh allocation fits exactly");
    expect_budget(layout_text_budgeted(&run("A"), &resolver, &limits, &mut budget), "font bytes");
}

/// CR-005: repeated graphemes neither primary nor fallback can cover must
/// not re-shape the remaining suffix per grapheme (quadratic work that
/// exhausts shaping_runs). Counts scale to the character cap.
#[test]
fn repeated_uncovered_graphemes_do_not_exhaust_shaping() {
    for reps in [100usize, 1000, 4000, 8192] {
        let text = "a\u{307}".repeat(reps);
        // Distinct fallback face with Hack's coverage (base yes, mark no),
        // mirroring the §3 scenario repeated.
        let resolver = Chain::new(hack(), vec![with_id(&hack(), 3)]);
        let lay =
            layout_text(&run(&text), &resolver, &TextLimits::default()).unwrap_or_else(|e| panic!("{reps} repetitions must lay out, got {e:?}"));
        assert_eq!(lay.missing_glyphs, reps, "{reps} repetitions: every combining mark is missing");
        assert_eq!(lay.fallback_faces, 0, "{reps} repetitions: no partial candidate is accepted");
        assert!(
            resolver.fallback_calls.load(Ordering::Relaxed) <= 4,
            "{reps} repetitions: resolver lookups stay bounded, got {}",
            resolver.fallback_calls.load(Ordering::Relaxed)
        );
    }
}

/// GC-EMF-011B R1 (CR-005): segment-boundary search examines each missing
/// grapheme a constant number of times — visits and shaped scalars stay
/// linear in the repetition count even when every candidate fails.
#[test]
fn segment_search_visits_are_linear() {
    for reps in [100usize, 1000, 8192] {
        let text = "a\u{307}".repeat(reps);
        let resolver = Chain::new(hack(), vec![with_id(&hack(), 3)]);
        let mut budget = TextBudget::new();
        let lay = layout_text_budgeted(&run(&text), &resolver, &TextLimits::default(), &mut budget)
            .unwrap_or_else(|e| panic!("{reps} repetitions must lay out, got {e:?}"));
        assert_eq!(lay.missing_glyphs, reps);
        assert!(
            budget.segment_visits() <= 2 * reps + 2,
            "{reps} repetitions: {} segment visits (quadratic would be ~{})",
            budget.segment_visits(),
            reps * reps / 2
        );
        assert!(budget.shaped_scalars() <= 2 * reps + 16, "{reps} repetitions: {} shaped scalars", budget.shaped_scalars());
    }
}

/// GC-EMF-011B R1 (fallback memo memory): an oversized candidate is
/// skipped without admission or caching bypass, and the search reaches
/// the covering face behind it.
#[test]
fn oversized_candidate_is_skipped_not_cached_or_admitted() {
    let ubuntu_f = ubuntu();
    let ub = ubuntu_f.data.len();
    let mut oversized = with_id(&hack(), 50);
    oversized.data = Arc::from(vec![0u8; ub + 1].into_boxed_slice());
    let limits = TextLimits { max_font_bytes: ub, ..TextLimits::default() };
    let resolver = Chain::new(hack(), vec![oversized, ubuntu_f.clone()]);
    let lay = layout_text(&run("a\u{307}"), &resolver, &limits).expect("covering candidate behind the oversized one");
    assert_eq!(lay.missing_glyphs, 0, "Ubuntu covers the whole grapheme");
    assert_eq!(lay.fallback_faces, 1, "only the covering face is admitted");
}

/// GC-EMF-011B R1 (fallback memo memory): many distinct candidate
/// allocations under a one-face byte cap still complete correctly —
/// caches clear instead of growing without bound, and repeated Arc
/// clones of one allocation count once.
#[test]
fn fallback_caches_stay_within_combined_byte_cap() {
    let ubuntu_f = ubuntu();
    let ub = ubuntu_f.data.len();
    let limits = TextLimits { max_font_bytes: ub, ..TextLimits::default() };
    // Distinct fresh allocations (same bytes) as candidates for many
    // distinct missing characters: combined cache bytes must stay capped
    // at one face, so entries turn over instead of accumulating.
    struct FreshCopies {
        template: ResolvedFace,
        next: AtomicUsize,
    }
    impl FontResolver for FreshCopies {
        fn resolve(&self, _r: &FontRequest) -> Option<ResolvedFace> {
            Some(self.template.clone())
        }
        fn fallback_for(&self, _ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
            let id = self.next.fetch_add(1, Ordering::Relaxed) as u64 + 500;
            if exclude.contains(&FaceId(id)) {
                return None;
            }
            let mut f = self.template.clone();
            f.id = FaceId(id);
            f.data = Arc::from(&self.template.data[..]);
            Some(f)
        }
    }
    let distinct: Vec<char> = (0..40).map(|i| char::from_u32(0x1F600 + i).expect("scalar")).collect();
    let text: String = distinct.iter().collect();
    let resolver = FreshCopies { template: ubuntu_f.clone(), next: AtomicUsize::new(0) };
    let lay = layout_text(&run(&text), &resolver, &limits).expect("completes under the byte cap via cache turnover");
    assert_eq!(lay.missing_glyphs, 40, "no candidate covers emoji; all counted missing: {lay:?}");

    // The same Arc handed out repeatedly (distinct ids) counts once:
    // a one-face cap admits the second run's layout.
    let shared = SharedQueue(Mutex::new(VecDeque::from([with_id(&ubuntu_f, 71), with_id(&ubuntu_f, 72)])));
    let mut budget = TextBudget::new();
    layout_text_budgeted(&run("A"), &shared, &limits, &mut budget).expect("first shared-Arc face");
    layout_text_budgeted(&run("B"), &shared, &limits, &mut budget).expect("same allocation again is free");
}

/// GC-EMF-012 F1/F3: with only two fallback attempts, an oversized first
/// candidate (deliberately uncached) must be charged once - the boundary
/// pass's decision is reused, leaving the second attempt for Ubuntu, even
/// when the same grapheme repeats and metadata is memoized by character.
#[test]
fn oversized_first_candidate_charged_once() {
    let ubuntu_f = ubuntu();
    let ub = ubuntu_f.data.len();
    let mut oversized = with_id(&hack(), 50);
    oversized.data = Arc::from(vec![0u8; ub + 1].into_boxed_slice());
    let limits = TextLimits { max_font_bytes: ub, max_fallback_attempts: 2, ..TextLimits::default() };
    let resolver = Chain::new(hack(), vec![oversized, ubuntu_f]);
    let lay = layout_text(&run("a\u{307}"), &resolver, &limits).expect("Ubuntu reached within two attempts");
    assert_eq!(lay.missing_glyphs, 0);
    assert_eq!(lay.fallback_faces, 1);
    let repeated_resolver = Chain::new(
        hack(),
        vec![
            {
                let mut oversized = with_id(&hack(), 50);
                oversized.data = Arc::from(vec![0u8; ub + 1].into_boxed_slice());
                oversized
            },
            ubuntu(),
        ],
    );
    let repeated = layout_text(&run("a\u{307}a\u{307}"), &repeated_resolver, &limits).expect("repeated grapheme reaches Ubuntu in two queries");
    assert_eq!(repeated.missing_glyphs, 0);
    assert_eq!(repeated.fallback_faces, 1);
    assert_eq!(repeated_resolver.fallback_calls.load(Ordering::Relaxed), 2, "one oversized query and one covering query");
}

/// GC-EMF-012 F2: retained candidate bytes are directly observed via Weak
/// tracking — peak live distinct fresh allocations during layout stays
/// within the combined cache cap plus the one in-flight candidate, and
/// nothing fresh survives the layout call.
#[test]
fn fallback_cache_peak_retained_bytes_bounded() {
    use std::sync::Weak;
    struct TrackingFresh {
        template: ResolvedFace,
        next: AtomicUsize,
        handed_out: Mutex<Vec<(Weak<[u8]>, usize)>>,
        peak: AtomicUsize,
    }
    impl TrackingFresh {
        fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }
        fn live_fresh_bytes(&self) -> usize {
            let mut seen: Vec<usize> = Vec::new();
            let mut total = 0usize;
            let mut handed = self.handed_out.lock().unwrap();
            handed.retain(|(w, _)| w.upgrade().is_some());
            for (w, len) in handed.iter() {
                if let Some(arc) = w.upgrade() {
                    let ptr = arc.as_ptr() as usize;
                    if !seen.contains(&ptr) && ptr != self.template.data.as_ptr() as usize {
                        seen.push(ptr);
                        total += len;
                    }
                }
            }
            total
        }
    }
    impl FontResolver for TrackingFresh {
        fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
            Some(self.template.clone())
        }
        fn fallback_for(&self, _ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
            let id = self.next.fetch_add(1, Ordering::Relaxed) as u64 + 500;
            if exclude.contains(&FaceId(id)) {
                return None;
            }
            let mut f = self.template.clone();
            f.id = FaceId(id);
            f.data = Arc::from(&self.template.data[..]);
            self.handed_out.lock().unwrap().push((Arc::downgrade(&f.data), f.data.len()));
            let live = self.live_fresh_bytes();
            self.peak.fetch_max(live, Ordering::SeqCst);
            Some(f)
        }
    }
    let template = ubuntu();
    let len = template.data.len();
    let limits = TextLimits { max_font_bytes: len, ..TextLimits::default() };
    let resolver = TrackingFresh { template, next: AtomicUsize::new(0), handed_out: Mutex::new(Vec::new()), peak: AtomicUsize::new(0) };
    let distinct: Vec<char> = (0..40).map(|i| char::from_u32(0x1F600 + i).expect("scalar")).collect();
    let text: String = distinct.iter().collect();
    let lay = layout_text(&run(&text), &resolver, &limits).expect("completes under the cap");
    assert_eq!(lay.missing_glyphs, 40);
    // Bound: combined caches hold ≤ cap (one fresh allocation here), plus
    // the candidate currently being tried and the one just handed out.
    assert!(resolver.peak() <= 3 * len, "peak retained fresh bytes {} exceeds combined cache cap ({len}) + in-flight candidates", resolver.peak());
    assert_eq!(resolver.live_fresh_bytes(), 0, "no fresh candidate allocation survives the layout call");
}

/// CR-018: a face carrying variation settings shapes through the selected
/// instance. On a static face (no fvar axes) the instance must be a no-op:
/// same advances and glyphs as the same face without settings — the
/// plumbing must not perturb ordinary shaping. (No open-license variable
/// font ships in this repo; metric changes on a real fvar face are
/// probed locally in 011B evidence, see UPSTREAM_REPRO_ADDITIONS.md.)
#[test]
fn variation_instance_on_static_face_is_a_noop() {
    let mut varied = ubuntu();
    varied.variations = Arc::from([(0x7767_6874u32, 700.0f32)].as_slice()); // 'wght' 700
    let plain = layout_text(&run("Hamburgefonstiv"), &One(ubuntu()), &TextLimits::default()).expect("lays out");
    let with_instance = layout_text(&run("Hamburgefonstiv"), &One(varied), &TextLimits::default()).expect("lays out with instance");
    assert_eq!(with_instance.glyphs.len(), plain.glyphs.len(), "same glyphs");
    assert!(
        (with_instance.width - plain.width).abs() <= plain.width * 1e-9,
        "static face ignores the axis: {} vs {}",
        with_instance.width,
        plain.width
    );
}
