//! Cartesian data-label placement regressions: stacked inside positions, imported `bottom`
//! positions on line/scatter points, and left/right on horizontal bars.

use gridcraft_model::ChartDataLabels;

use super::{ApproxMeasure, Chart, ChartData, ChartKind, HAlign, LegendPos, Prim, Rgba, SeriesData, VAlign, chart, render};

const SERIES: Rgba = [20, 96, 130, 255];

fn series(values: &[f64], kind: ChartKind) -> SeriesData {
    SeriesData {
        name: "North".into(),
        values: values.iter().map(|v| Some(*v)).collect(),
        color: SERIES,
        kind,
        number_format: "0".into(),
        ..SeriesData::default()
    }
}

fn data(kind: ChartKind, values: &[f64]) -> ChartData {
    ChartData {
        categories: (0..values.len()).map(|i| format!("C{i}")).collect(),
        series: vec![series(values, kind)],
        ..ChartData::default()
    }
}

fn plain(kind: ChartKind) -> Chart {
    let mut c = chart(kind);
    c.title = None;
    c.legend = LegendPos::None;
    c
}

fn label_at(prims: &[Prim], text: &str) -> (f32, f32, HAlign, VAlign) {
    prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { x, y, text: t, align, valign, role, .. } if role == "data_labels" && t == text => Some((*x, *y, *align, *valign)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing data label {text}"))
}

/// The series bar whose horizontal centre is `x` (vertical bars), as `(x, y, w, h)`.
fn bar_centered_at_x(prims: &[Prim], x: f32) -> (f32, f32, f32, f32) {
    prims
        .iter()
        .find_map(|p| match p {
            Prim::Rect { x: bx, y, w, h, fill: Some(f), .. } if *f == SERIES && (bx + w / 2.0 - x).abs() < 0.01 => Some((*bx, *y, *w, *h)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing bar centred at x {x}"))
}

/// The series bar whose vertical centre is `y` (horizontal bars), as `(x, y, w, h)`.
fn bar_centered_at_y(prims: &[Prim], y: f32) -> (f32, f32, f32, f32) {
    prims
        .iter()
        .find_map(|p| match p {
            Prim::Rect { x, y: by, w, h, fill: Some(f), .. } if *f == SERIES && (by + h / 2.0 - y).abs() < 0.01 => Some((*x, *by, *w, *h)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing bar centred at y {y}"))
}

fn with_position(mut c: Chart, position: Option<&str>) -> Chart {
    c.format.data_label_options = Some(ChartDataLabels { position: position.map(str::to_string), ..Default::default() });
    c
}

fn close(actual: f32, expected: f32, what: &str) {
    assert!((actual - expected).abs() < 0.01, "{what}: {actual} != {expected}");
}

#[test]
fn stacked_columns_honor_inside_end_and_inside_base() {
    let kind = ChartKind::ColumnStacked;
    let d = data(kind, &[10.0, 20.0, 30.0]);
    for (position, along_bar) in [("insideEnd", 0.15), ("insideBase", 0.85)] {
        let prims = render(&with_position(plain(kind), Some(position)), &d, 640.0, 400.0, &ApproxMeasure);
        for text in ["10", "20", "30"] {
            let (x, y, align, valign) = label_at(&prims, text);
            assert_eq!(align, HAlign::Center);
            assert_eq!(valign, VAlign::Middle);
            let (_, by, _, bh) = bar_centered_at_x(&prims, x);
            close(y, by + bh * along_bar, &format!("{position} label {text}"));
        }
    }
    // No position keeps the centred stacked fallback.
    let prims = render(&with_position(plain(kind), None), &d, 640.0, 400.0, &ApproxMeasure);
    let (x, y, _, _) = label_at(&prims, "10");
    let (_, by, _, bh) = bar_centered_at_x(&prims, x);
    close(y, by + bh / 2.0, "unpositioned stacked column label");
}

#[test]
fn stacked_bars_honor_inside_end_and_inside_base() {
    let kind = ChartKind::BarStacked;
    let d = data(kind, &[10.0, 20.0, 30.0]);
    for (position, along_bar) in [("insideEnd", 0.85), ("insideBase", 0.15)] {
        let prims = render(&with_position(plain(kind), Some(position)), &d, 640.0, 400.0, &ApproxMeasure);
        for text in ["10", "20", "30"] {
            let (x, y, align, valign) = label_at(&prims, text);
            assert_eq!(align, HAlign::Center);
            assert_eq!(valign, VAlign::Middle);
            let (bx, _, bw, _) = bar_centered_at_y(&prims, y);
            close(x, bx + bw * along_bar, &format!("{position} label {text}"));
        }
    }
    // No position keeps the centred stacked fallback.
    let prims = render(&with_position(plain(kind), None), &d, 640.0, 400.0, &ApproxMeasure);
    let (x, y, _, _) = label_at(&prims, "10");
    let (bx, _, bw, _) = bar_centered_at_y(&prims, y);
    close(x, bx + bw / 2.0, "unpositioned stacked bar label");
}

#[test]
fn line_and_scatter_labels_honor_imported_bottom() {
    for (kind, offset) in [(ChartKind::LineMarkers, 5.0), (ChartKind::Scatter, 6.0)] {
        let d = data(kind, &[10.0]);
        let default = render(&plain(kind), &d, 640.0, 400.0, &ApproxMeasure);
        let (dx, dy, _, default_valign) = label_at(&default, "10");
        assert_eq!(default_valign, VAlign::Bottom, "{kind:?} default label sits above the point");
        // XLSX imports dLblPos="b" as `bottom`; the legacy model spelling is `below`.
        for position in ["bottom", "below"] {
            let prims = render(&with_position(plain(kind), Some(position)), &d, 640.0, 400.0, &ApproxMeasure);
            let (x, y, align, valign) = label_at(&prims, "10");
            assert_eq!(align, HAlign::Center, "{kind:?} {position}");
            assert_eq!(valign, VAlign::Top, "{kind:?} {position} must sit below the point");
            close(x, dx, &format!("{kind:?} {position} x"));
            close(y, dy + 2.0 * offset, &format!("{kind:?} {position} y"));
        }
    }
}

#[test]
fn horizontal_bars_honor_left_and_right_positions() {
    let kind = ChartKind::BarClustered;
    let d = data(kind, &[10.0, -20.0, 30.0]);
    for (position, outside_end, align) in [("left", -1.0, HAlign::Right), ("right", 1.0, HAlign::Left)] {
        let prims = render(&with_position(plain(kind), Some(position)), &d, 640.0, 400.0, &ApproxMeasure);
        for text in ["10", "-20", "30"] {
            let (x, y, halign, valign) = label_at(&prims, text);
            assert_eq!(halign, align, "{position} label {text} alignment");
            assert_eq!(valign, VAlign::Middle);
            let (bx, _, bw, _) = bar_centered_at_y(&prims, y);
            let expected = if outside_end < 0.0 { bx - 3.0 } else { bx + bw + 3.0 };
            close(x, expected, &format!("{position} label {text} x"));
        }
    }
}
