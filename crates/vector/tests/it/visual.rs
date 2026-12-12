//! Autonomous visual checks over our own fixtures: no prototype, GDI, network or
//! environment variable. They assert colours, transparency and geometry, not a
//! stored hash, because a renderer hash is platform-fragile.

use std::collections::HashSet;

use gridcraft_vector::{RasterSize, RenderLimits, parse, rasterize};

use crate::support::{GDI_FILLS, GDI_MIXED, GDI_MIXED_PLACEABLE, GDI_RECT, GDI_STROKES, PATTERN, VECTOR_SIMPLE};

fn render(bytes: &[u8], width: u32, height: u32) -> gridcraft_vector::Raster {
    let parsed = parse(bytes, &RenderLimits::default()).expect("parses");
    rasterize(&parsed, RasterSize::new(width, height).expect("size"), &RenderLimits::default()).expect("renders")
}

fn pixel(raster: &gridcraft_vector::Raster, x: usize, y: usize) -> [u8; 4] {
    let at = (y * raster.size().width() as usize + x) * 4;
    raster.rgba()[at..at + 4].try_into().expect("four channels")
}

fn any_pixel(raster: &gridcraft_vector::Raster, f: impl Fn([u8; 4]) -> bool) -> bool {
    raster.rgba().chunks_exact(4).any(|p| f(p.try_into().expect("four channels")))
}

#[test]
fn vector_simple_has_expected_colours_geometry_and_transparency() {
    let raster = render(VECTOR_SIMPLE, 320, 240);
    for (x, y) in [(0, 0), (319, 0), (0, 239), (319, 239)] {
        assert_eq!(pixel(&raster, x, y)[3], 0, "corner {x},{y} is transparent");
    }
    let red = any_pixel(&raster, |p| p[0] > 150 && p[1] < 100 && p[2] < 100 && p[3] > 0);
    let green = any_pixel(&raster, |p| p[1] > 150 && p[0] < 100 && p[2] < 100 && p[3] > 0);
    let blue = any_pixel(&raster, |p| p[2] > 150 && p[0] < 100 && p[1] < 100 && p[3] > 0);
    assert!(red && green && blue, "red={red} green={green} blue={blue}");

    let mut min = (usize::MAX, usize::MAX);
    let mut max = (0usize, 0usize);
    for y in 0..raster.size().height() as usize {
        for x in 0..raster.size().width() as usize {
            if pixel(&raster, x, y)[3] > 0 {
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
        }
    }
    assert!(min.0 >= 10 && min.1 >= 10 && max.0 <= 310 && max.1 <= 210, "content bounds {min:?}-{max:?}");
    assert!(max.0 - min.0 > 250 && max.1 - min.1 > 150, "the drawing spans the frame");

    let again = render(VECTOR_SIMPLE, 320, 240);
    assert_eq!(raster.rgba(), again.rgba(), "same size is deterministic");
}

#[test]
fn pattern_keeps_several_colours_and_transparent_areas() {
    let raster = render(PATTERN, 640, 360);
    let mut colours = HashSet::new();
    let mut transparent = false;
    for p in raster.rgba().chunks_exact(4) {
        let p: [u8; 4] = p.try_into().expect("four channels");
        if p[3] == 0 {
            transparent = true;
        } else {
            colours.insert([p[0], p[1], p[2]]);
        }
    }
    assert!(transparent, "the target has unpainted pixels");
    assert!(colours.len() > 4, "the pattern and its underlays keep their colours: {}", colours.len());
}

/// The WMF fixtures recorded by Windows GDI (`generators/make_gdi_wmf.ps1`),
/// played back at 500x400 for a 1000x800 window (scale 0.5). Sample points
/// are the shape centres/centroids and stroke midpoints from that generator,
/// far from anti-aliased edges; Windows `PlayMetaFile` shows the same colours
/// there (GC-EMF-003C-R4 reference PNGs).
#[test]
fn gdi_generated_wmf_keep_their_fill_and_stroke_colours() {
    fn near(raster: &gridcraft_vector::Raster, x: usize, y: usize, want: [u8; 3]) {
        let got = pixel(raster, x, y);
        assert_eq!(got[3], 255, "interior ({x},{y}) is opaque");
        for c in 0..3 {
            assert!((i32::from(got[c]) - i32::from(want[c])).abs() <= 4, "({x},{y}) channel {c}: got {got:?}, want {want:?}");
        }
    }

    let rect = render(GDI_RECT, 500, 400);
    near(&rect, 150, 125, [0x33, 0x66, 0xCC]);
    assert_eq!(pixel(&rect, 0, 0)[3], 0, "outside the rectangle stays transparent");
    // The rectangle (100,100)-(500,400) logical is (50,50)-(250,200) here,
    // widened by half its 4px stroke.
    let (mut min, mut max) = ((usize::MAX, usize::MAX), (0usize, 0usize));
    for y in 0..400usize {
        for x in 0..500usize {
            if pixel(&rect, x, y)[3] > 0 {
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
        }
    }
    assert!(max.0 - min.0 > 190 && max.1 - min.1 > 140, "rectangle span {min:?}-{max:?}");
    assert!(min.0 >= 40 && min.1 >= 40 && max.0 <= 260 && max.1 <= 210, "rectangle bounds {min:?}-{max:?}");

    let fills = render(GDI_FILLS, 500, 400);
    near(&fills, 115, 105, [220, 40, 40]);
    near(&fills, 300, 105, [30, 170, 80]);
    near(&fills, 250, 286, [40, 80, 220]);

    let strokes = render(GDI_STROKES, 500, 400);
    near(&strokes, 128, 45, [220, 40, 40]);
    near(&strokes, 350, 45, [30, 170, 80]);
    near(&strokes, 170, 278, [40, 80, 220]);
    near(&strokes, 250, 380, [200, 40, 160]);
    assert_eq!(pixel(&strokes, 250, 200)[3], 0, "inside the unfilled ellipse is untouched");

    for bytes in [GDI_MIXED, GDI_MIXED_PLACEABLE] {
        let mixed = render(bytes, 500, 400);
        near(&mixed, 128, 102, [240, 150, 30]);
        near(&mixed, 365, 102, [0, 170, 170]);
        near(&mixed, 210, 306, [150, 60, 200]);
        near(&mixed, 428, 282, [30, 30, 160]);
    }

    // The same picture rasterized directly at a stretched aspect (1000x800
    // picture into 640x320): interiors stay pure and geometry follows the
    // target, which is why the UI cache may not squash a differently-shaped
    // cached raster into it instead (GC-EMF-003D §5).
    let stretched = render(GDI_MIXED, 640, 320);
    near(&stretched, 163, 82, [240, 150, 30]);
    near(&stretched, 467, 82, [0, 170, 170]);
    near(&stretched, 269, 245, [150, 60, 200]);
    near(&stretched, 547, 226, [30, 30, 160]);
}
