//! Frozen-contract tests: the 187 presets, their metadata and the geometry bounds every category
//! implementation must honour.

use std::collections::HashSet;

use super::*;

const SIZES: [(f32, f32); 3] = [(100.0, 100.0), (200.0, 60.0), (60.0, 200.0)];

#[test]
fn preset_count_is_frozen() {
    assert_eq!(PRESET_COUNT, 187);
    assert_eq!(ShapePreset::ALL.len(), PRESET_COUNT);
}

#[test]
fn every_preset_has_metadata_and_a_unique_xml_name() {
    let mut xml_names = HashSet::new();
    for &preset in &ShapePreset::ALL {
        let xml = preset.xml_name();
        assert!(!xml.is_empty(), "{preset:?}: empty xml name");
        assert!(xml.chars().all(|c| c.is_ascii_alphanumeric()), "{preset:?}: `{xml}` is not a prst token");
        assert!(xml_names.insert(xml), "duplicate xml name `{xml}`");
        assert!(!preset.label().is_empty(), "{preset:?}: empty label");
    }
    assert_eq!(xml_names.len(), PRESET_COUNT);
}

#[test]
fn excel_gallery_shows_150_presets() {
    let visible = ShapePreset::ALL.iter().filter(|p| p.excel_visible()).count();
    assert_eq!(visible, 150);
}

#[test]
fn category_counts_sum_to_187() {
    let expected = [
        (Category::Lines, 12),
        (Category::BasicShapes, 63),
        (Category::BlockArrows, 24),
        (Category::Rectangles, 9),
        (Category::EquationShapes, 6),
        (Category::Flowchart, 29),
        (Category::StarsAndBanners, 21),
        (Category::Callouts, 23),
    ];
    let mut total = 0;
    for (category, count) in expected {
        let actual = ShapePreset::ALL.iter().filter(|p| p.category() == category).count();
        assert_eq!(actual, count, "{category:?}");
        total += actual;
    }
    assert_eq!(total, PRESET_COUNT);
    assert_eq!(ShapePreset::ALL.iter().filter(|p| p.category() == Category::Recent).count(), 0);
}

#[test]
fn all_is_grouped_in_gallery_order() {
    let order = [
        Category::Lines,
        Category::BasicShapes,
        Category::BlockArrows,
        Category::Rectangles,
        Category::EquationShapes,
        Category::Flowchart,
        Category::StarsAndBanners,
        Category::Callouts,
    ];
    let mut categories = ShapePreset::ALL.iter().map(|p| p.category());
    let mut current = categories.next();
    for category in order {
        while current == Some(category) {
            current = categories.next();
        }
    }
    assert_eq!(current, None, "ALL is not grouped by category in gallery order");
}

#[test]
fn geometry_stays_inside_the_bounding_box() {
    for &(width, height) in &SIZES {
        for &preset in &ShapePreset::ALL {
            let paths = geometry(preset, width, height);
            assert!(!paths.is_empty(), "{}: no paths", preset.xml_name());
            for path in &paths {
                assert!(!path.points.is_empty(), "{}: empty path", preset.xml_name());
                for point in &path.points {
                    let [x, y] = *point;
                    assert!(x.is_finite() && y.is_finite(), "{}: non-finite point {point:?}", preset.xml_name());
                    assert!(
                        (-0.01..=width + 0.01).contains(&x) && (-0.01..=height + 0.01).contains(&y),
                        "{}: {point:?} outside {width}x{height}",
                        preset.xml_name()
                    );
                }
            }
        }
    }
}

#[test]
fn only_the_holed_presets_mark_a_hole() {
    for &(width, height) in &SIZES {
        for &preset in &ShapePreset::ALL {
            let paths = geometry(preset, width, height);
            let holed: Vec<usize> = paths.iter().enumerate().filter(|(_, p)| p.hole).map(|(i, _)| i).collect();
            for &i in &holes(&paths, 0) {
                assert!(paths[i].closed, "{}: hole {i} is not a closed contour", preset.xml_name());
            }
            let expected: &[usize] = match preset {
                ShapePreset::Donut | ShapePreset::Frame | ShapePreset::Funnel => &[1],
                ShapePreset::NoSmoking => &[1, 2],
                _ => &[],
            };
            assert_eq!(holed, expected, "{}: holed contours", preset.xml_name());
            assert_eq!(holes(&paths, 0), expected, "{}: the holes belong to the outline", preset.xml_name());
            for &i in &holes(&paths, 0) {
                assert!(paths[i].closed, "{}: hole {i} is not a closed contour", preset.xml_name());
            }
        }
    }
}

#[test]
fn invalid_dimensions_return_no_geometry_instead_of_panicking() {
    for &(width, height) in &[(-20.0f32, 100.0f32), (100.0, -20.0), (0.0, 100.0), (100.0, 0.0), (f32::NAN, 100.0), (100.0, f32::INFINITY)] {
        let zero_side = (width == 0.0) != (height == 0.0);
        for &preset in &ShapePreset::ALL {
            if zero_side && preset.category() == Category::Lines {
                assert!(!geometry(preset, width, height).is_empty(), "{} at {width}x{height}", preset.xml_name());
                continue;
            }
            assert!(geometry(preset, width, height).is_empty(), "{} at {width}x{height}", preset.xml_name());
        }
    }
    assert!(!geometry(ShapePreset::Ellipse, 1.0, 1.0).is_empty(), "a positive box still draws");
    assert!(!geometry(ShapePreset::Line, 0.0, 100.0).is_empty(), "a vertical line with zero width draws");
    assert!(!geometry(ShapePreset::Line, 100.0, 0.0).is_empty(), "a horizontal line with zero height draws");
}

#[test]
fn legacy_kinds_keep_their_geometry() {
    let line = geometry(ShapePreset::Line, 100.0, 50.0);
    assert!(!line[0].closed);
    assert_eq!(line[0].points, vec![[0.0, 0.0], [100.0, 50.0]]);

    assert_eq!(geometry(ShapePreset::Rect, 100.0, 50.0)[0].points.len(), 4);
    assert_eq!(geometry(ShapePreset::Triangle, 100.0, 50.0)[0].points.len(), 3);
    assert!(geometry(ShapePreset::Ellipse, 100.0, 50.0)[0].points.len() >= 32);
    assert!(geometry(ShapePreset::RoundRect, 100.0, 50.0)[0].points.len() > 4);

    let arrow = geometry(ShapePreset::RightArrow, 100.0, 50.0);
    assert!(arrow[0].closed);
    assert!(arrow[0].points.iter().any(|&[x, y]| x == 100.0 && y == 25.0), "arrow tip missing: {:?}", arrow[0].points);
}

fn winding_number(p: [f32; 2], poly: &[[f32; 2]]) -> i32 {
    let mut winding = 0;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let side = (b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1]);
        if a[1] <= p[1] {
            if b[1] > p[1] && side > 0.0 {
                winding += 1;
            }
        } else if b[1] <= p[1] && side < 0.0 {
            winding -= 1;
        }
    }
    winding
}

fn point_in_polygon(p: [f32; 2], poly: &[[f32; 2]]) -> bool {
    let n = poly.len();
    let mut inside = false;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

#[test]
fn native_arrow_and_basic_presets_follow_their_definitions() {
    let lru = geometry(ShapePreset::LeftRightUpArrow, 100.0, 100.0);
    assert!(lru[0].closed);
    assert!(!point_in_polygon([50.0, 95.0], &lru[0].points), "the native preset has no downward stem");
    assert!(point_in_polygon([50.0, 70.0], &lru[0].points), "the crossbar holds the up arrow's shaft");
    assert!(point_in_polygon([10.0, 75.0], &lru[0].points), "the left head sits on the lower crossbar");

    let bolt = geometry(ShapePreset::LightningBolt, 100.0, 100.0);
    assert!(bolt[0].points.iter().any(|p| (p[0] - 100.0).abs() < 0.01 && (p[1] - 100.0).abs() < 0.01), "bolt reaches the bottom-right corner");
    assert!(!point_in_polygon([75.0, 10.0], &bolt[0].points), "bolt does not fill the top-right corner");

    let drop = geometry(ShapePreset::Teardrop, 100.0, 100.0);
    for target in [[0.0, 50.0], [100.0, 0.0], [100.0, 50.0], [50.0, 100.0]] {
        assert!(drop[0].points.iter().any(|p| (p[0] - target[0]).abs() < 0.05 && (p[1] - target[1]).abs() < 0.05), "teardrop misses {target:?}");
    }

    for preset in [ShapePreset::LeftBrace, ShapePreset::RightBrace, ShapePreset::LeftBracket, ShapePreset::RightBracket] {
        let paths = geometry(preset, 100.0, 100.0);
        assert!(paths.iter().any(|p| p.closed && !p.stroke), "{preset:?}: fill-only body");
        assert!(paths.iter().any(|p| !p.closed && p.stroke), "{preset:?}: open outline");
    }
    for preset in [ShapePreset::BracePair, ShapePreset::BracketPair] {
        let paths = geometry(preset, 100.0, 100.0);
        assert!(paths.iter().any(|p| p.closed && !p.stroke), "{preset:?}: fill-only body");
        assert_eq!(paths.iter().filter(|p| !p.closed).count(), 2, "{preset:?}: two open outlines");
    }
    // Native Cloud includes (50,90), which the old four-circle union excluded as a bottom dent.
    let cloud = geometry(ShapePreset::Cloud, 100.0, 100.0);
    assert!(cloud[0].closed && cloud[0].points.len() > 100);
    assert_ne!(winding_number([50.0, 90.0], &cloud[0].points), 0, "the native cloud fills the bottom middle");
    // Native No Smoking carries two segment-shaped holes (the diagonal slash is the fill left
    // between them), not strokes ending inside the ring at (19, 19).
    let no_smoking = geometry(ShapePreset::NoSmoking, 100.0, 100.0);
    assert_eq!(no_smoking.len(), 3);
    assert!(no_smoking[0].closed && !no_smoking[0].hole);
    assert!(no_smoking[1].hole && no_smoking[2].hole);
    assert!(no_smoking[1].points.len() > 4 && no_smoking[2].points.len() > 4, "segment holes keep their curved arc");
    // Native Funnel has a holed elliptical opening centered at (w/2, h/4).
    let funnel = geometry(ShapePreset::Funnel, 100.0, 100.0);
    assert_eq!(funnel.len(), 2);
    assert!(funnel[1].hole);
    assert!(point_in_polygon([50.0, 25.0], &funnel[1].points), "the mouth opening covers the center");
    assert!(point_in_polygon([50.0, 25.0], &funnel[0].points), "the outer contour still bounds it");
    // The left brace pair outline includes its upper-left arc up to the top edge (x2 = 2*x1).
    let pair = geometry(ShapePreset::BracePair, 100.0, 100.0);
    let left = pair.iter().find(|p| !p.closed).expect("left outline");
    let end = left.points.last().copied().expect("outline endpoint");
    assert!((end[0] - 16.6667).abs() < 0.01 && end[1].abs() < 0.01, "left outline ends at the top of the upper arc: {end:?}");
}

/// The funnel's mouth opening stays inside its outer contour at wide and tall aspect ratios, and
/// tiny boxes keep relative hole radii instead of an oversized absolute floor.
#[test]
fn native_holes_stay_inside_their_outlines() {
    for (w, h) in [(200.0f32, 60.0f32), (60.0, 200.0)] {
        let funnel = geometry(ShapePreset::Funnel, w, h);
        assert!(
            funnel[1].points.iter().all(|&p| point_in_polygon(p, &funnel[0].points)),
            "funnel mouth hole stays inside the outer contour at {w}x{h}"
        );
    }
    for preset in [ShapePreset::NoSmoking, ShapePreset::Funnel] {
        let tiny = geometry(preset, 0.001, 0.001);
        assert!(!tiny.is_empty(), "{preset:?}: tiny box still draws");
        let outer = tiny.iter().find(|p| p.closed && !p.hole).expect("outer contour");
        for hole in tiny.iter().filter(|p| p.hole) {
            assert!(hole.points.iter().all(|&q| point_in_polygon(q, &outer.points)), "{preset:?}: tiny hole stays inside the outer contour");
        }
    }
}
