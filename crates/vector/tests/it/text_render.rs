//! Text rasterization through `rasterize_with_fonts` (GC-EMF-004C) with the deterministic
//! bundled Ubuntu Light face. `rasterize` without a resolver still refuses text.

use std::sync::Arc;

use gridcraft_vector::{
    FaceId, FontRequest, FontResolver, MetafileError, Raster, RasterSize, RenderLimits, ResolvedFace, TextLimits, parse, rasterize,
    rasterize_with_fonts,
};

use crate::support::{
    TEXT_BACKGROUND, TEXT_CLIPPED, TEXT_CYRILLIC, TEXT_DECOR, TEXT_ENGINEERING, TEXT_LATIN, TEXT_MISSING_FONT, TEXT_MISSING_GLYPH, TEXT_MIXED,
    TEXT_ROTATED, TEXT_WIDTH,
};

struct OneFace(ResolvedFace);

impl FontResolver for OneFace {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        Some(self.0.clone())
    }
}

fn one_face() -> OneFace {
    let face = ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false)
        .expect("Ubuntu Light parses");
    OneFace(face)
}

fn render(bytes: &[u8]) -> Raster {
    let parsed = parse(bytes, &RenderLimits::default()).expect("parses");
    rasterize_with_fonts(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &one_face(), &TextLimits::default())
        .expect("renders with fonts")
}

fn pixel(r: &Raster, x: usize, y: usize) -> [u8; 4] {
    let at = (y * r.size().width() as usize + x) * 4;
    r.rgba()[at..at + 4].try_into().expect("four channels")
}

/// Count pixels in a rectangle satisfying `paint` (logical 1000x800 → 640x512 px: ×0.64).
fn count_in(r: &Raster, logical: (u32, u32, u32, u32), paint: impl Fn([u8; 4]) -> bool) -> usize {
    let (x0, y0, x1, y1) = (logical.0 * 64 / 100, logical.1 * 64 / 100, logical.2 * 64 / 100, logical.3 * 64 / 100);
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| paint(pixel(r, x as usize, y as usize))).count()
}

fn let_dark(p: [u8; 4]) -> bool {
    p[3] > 128 && p[0] < 128 && p[1] < 128 && p[2] < 128
}

#[test]
fn latin_text_renders_only_with_a_resolver() {
    let parsed = parse(TEXT_LATIN, &RenderLimits::default()).expect("parses");
    let refused = rasterize(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default());
    assert!(matches!(refused, Err(MetafileError::UnsupportedRendering("text"))), "plain rasterize still refuses text: {refused:?}");
    let raster = render(TEXT_LATIN);
    let dark = count_in(&raster, (60, 90, 420, 200), let_dark);
    assert!(dark > 300, "first line has ink: {dark}");
}

#[test]
fn cyrillic_and_engineering_text_render() {
    let raster = render(TEXT_CYRILLIC);
    assert!(count_in(&raster, (60, 90, 420, 200), let_dark) > 200, "«Привет, мир!» line has ink");
    let raster = render(TEXT_ENGINEERING);
    // Line 1 is dark blue (10,60,140), so a neutral-dark predicate would miss it.
    let blue_ink = |p: [u8; 4]| p[3] > 128 && p[2] > 100 && p[0] < 80 && p[1] < 120;
    assert!(count_in(&raster, (60, 90, 700, 200), blue_ink) > 200, "engineering line 1 has ink");
}

#[test]
fn mixed_items_keep_record_order() {
    let raster = render(TEXT_MIXED);
    // Red fill inside the big rect, away from text and the blue outline.
    let red = pixel(&raster, 64, 64);
    assert!(red[0] > 150 && red[1] < 110 && red[2] < 110, "red fill at logical (100,100): {red:?}");
    // Black text ink over the red (the word sits at logical x120.., y180..).
    assert!(count_in(&raster, (120, 170, 460, 260), let_dark) > 100, "text ink over red");
    // Blue outline top edge at logical y140, x300..700 — drawn after the text.
    let blue = pixel(&raster, 320, 91);
    assert!(blue[2] > 120 && blue[0] < 110, "blue top edge at logical (500,142): {blue:?}");
    // The blue left edge crosses the text: in that column band blue must win a solid share
    // (if text were drawn last, glyphs would punch dark holes through most of the edge).
    let blue_in_band = count_in(&raster, (296, 150, 306, 330), |p| p[3] > 128 && p[2] > 110 && p[2] > p[0] + 30);
    assert!(blue_in_band > 60, "blue edge over text in the x≈300 column: {blue_in_band}");
}

#[test]
fn opaque_background_fills_the_cell_but_transparent_stays_clear() {
    let raster = render(TEXT_BACKGROUND);
    // Logical (600,115): inside the ETO_OPAQUE rect (80,100)-(620,170), past the text end.
    let p = pixel(&raster, 600 * 64 / 100, 115 * 64 / 100);
    assert!(p[0] > 200 && p[1] > 180 && p[2] < 210 && p[3] > 200, "yellow opaque cell area: {p:?}");
    let clear = pixel(&raster, 500 * 64 / 100, 260 * 64 / 100);
    assert!(clear[0] > 200 && clear[1] > 200 && clear[2] > 200, "transparent line's far right is just the white frame: {clear:?}");
}

#[test]
fn clipped_text_stops_at_the_clip_rect() {
    let raster = render(TEXT_CLIPPED);
    let red_ink = |p: [u8; 4]| p[3] > 128 && p[0] > 80 && p[1] < 100 && p[2] < 100;
    assert!(count_in(&raster, (120, 120, 480, 200), red_ink) > 100, "ink inside the clip");
    let beyond = pixel(&raster, 700 * 64 / 100, 150 * 64 / 100);
    assert!(beyond[0] > 200 && beyond[1] > 200 && beyond[2] > 200, "past the clip edge (logical x>500) only the white frame shows: {beyond:?}");
}

#[test]
fn rotated_and_decorated_text_render() {
    let raster = render(TEXT_ROTATED);
    assert!(count_in(&raster, (180, 400, 280, 660), let_dark) > 100, "vertical text ink");
    let raster = render(TEXT_DECOR);
    assert!(count_in(&raster, (70, 130, 500, 230), let_dark) > 200, "underlined line ink");
    assert!(count_in(&raster, (70, 370, 500, 460), let_dark) > 200, "struck line ink");
}

#[test]
fn missing_font_is_an_error_and_missing_glyphs_draw_notdef() {
    struct NoFont;
    impl FontResolver for NoFont {
        fn resolve(&self, _r: &FontRequest) -> Option<ResolvedFace> {
            None
        }
    }
    let parsed = parse(TEXT_MISSING_FONT, &RenderLimits::default()).expect("parses");
    let err = rasterize_with_fonts(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &NoFont, &TextLimits::default());
    assert!(matches!(err, Err(MetafileError::TextLayout(_))), "no silent substitution: {err:?}");

    // Ubuntu Light lacks the emoji: it must come out as a .notdef box, not vanish.
    let raster = render(TEXT_MISSING_GLYPH);
    assert!(count_in(&raster, (80, 110, 300, 210), let_dark) > 50, "A/emoji/B line has ink");
}

#[test]
fn font_width_widens_the_rendered_line() {
    fn dark_span(r: &Raster, logical_y: (u32, u32)) -> u32 {
        let y0 = logical_y.0 * 64 / 100;
        let y1 = logical_y.1 * 64 / 100;
        let mut min = u32::MAX;
        let mut max = 0u32;
        for y in y0..y1 {
            for x in 40..620u32 {
                let p = pixel(r, x as usize, y as usize);
                if let_dark(p) {
                    min = min.min(x);
                    max = max.max(x);
                }
            }
        }
        max.saturating_sub(min)
    }
    let raster = render(TEXT_WIDTH);
    let plain = dark_span(&raster, (110, 190));
    let wide = dark_span(&raster, (310, 390));
    assert!(wide > plain * 12 / 10, "width=36 line ({wide}px) is materially wider than width=0 ({plain}px)");
}

#[test]
fn text_limits_are_enforced_as_errors() {
    let parsed = parse(TEXT_LATIN, &RenderLimits::default()).expect("parses");
    let tiny_elements = TextLimits { max_total_outline_elements: 10, ..TextLimits::default() };
    let err = rasterize_with_fonts(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &one_face(), &tiny_elements);
    assert!(matches!(err, Err(MetafileError::TextLimit { reason: "outline elements", .. })), "{err:?}");

    let tiny_chars = TextLimits { max_chars_total: 5, ..TextLimits::default() };
    let err = rasterize_with_fonts(&parsed, RasterSize::new(640, 512).unwrap(), &RenderLimits::default(), &one_face(), &tiny_chars);
    assert!(matches!(err, Err(MetafileError::TextLimit { reason: "characters", .. })), "{err:?}");
}
