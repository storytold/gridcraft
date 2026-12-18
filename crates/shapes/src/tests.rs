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
            if matches!(preset, ShapePreset::Donut | ShapePreset::Frame | ShapePreset::NoSmoking) {
                assert_eq!(holed, vec![1], "{}: the inner contour is the hole", preset.xml_name());
                assert_eq!(holes(&paths, 0), vec![1], "{}: the hole belongs to the outline", preset.xml_name());
            } else {
                assert!(holed.is_empty(), "{} marks a hole {holed:?}", preset.xml_name());
                assert!(holes(&paths, 0).is_empty(), "{}: no hole to group", preset.xml_name());
            }
        }
    }
}

#[test]
fn invalid_dimensions_return_no_geometry_instead_of_panicking() {
    for &(width, height) in &[
        (-20.0f32, 100.0f32),
        (100.0, -20.0),
        (0.0, 100.0),
        (100.0, 0.0),
        (f32::NAN, 100.0),
        (100.0, f32::INFINITY),
    ] {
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
