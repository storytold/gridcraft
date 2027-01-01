//! Cartesian data-label placement regressions: stacked inside positions, imported `bottom`
//! positions on line/scatter points, and left/right on horizontal bars.

use gridcraft_model::{
    ChartBlur, ChartDataLabels, ChartEffects, ChartGlow, ChartPointFormat, ChartSeriesFormat, ChartSoftEdge, ChartSurface, ChartTextFormat,
};

use crate::render::TEXT;

const WHITE: Rgba = [0xFF, 0xFF, 0xFF, 0xFF];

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
    ChartData { categories: (0..values.len()).map(|i| format!("C{i}")).collect(), series: vec![series(values, kind)], ..ChartData::default() }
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

fn label_text<'a>(prims: &'a [Prim], role: &str) -> &'a Prim {
    prims.iter().find(|p| matches!(p, Prim::Text { role: r, .. } if r == role)).unwrap_or_else(|| panic!("missing {role} text"))
}

/// The effective text style `role`'s label was drawn with.
fn label_format<'a>(prims: &'a [Prim], role: &str) -> Option<&'a gridcraft_model::ChartTextFormat> {
    match label_text(prims, role) {
        Prim::Text { format, .. } => Some(format),
        _ => None,
    }
}

/// The colour `role`'s label text was drawn in.
fn label_color(prims: &[Prim], role: &str) -> Option<Rgba> {
    match label_text(prims, role) {
        Prim::Text { color, .. } => Some(*color),
        _ => None,
    }
}

#[test]
fn bold_labels_size_their_backdrop_with_the_bold_width() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let white = [255, 255, 255, 255];
    let box_around = |prims: &[Prim], (lx, ly): (f32, f32)| {
        prims
            .iter()
            .find_map(|p| match p {
                Prim::Rect { x, y, w, h, fill: Some(fill), .. }
                    if *fill == white && *w < 40.0 && *h < 20.0 && *x <= lx && lx <= *x + *w && *y <= ly && ly <= *y + *h =>
                {
                    Some(*w)
                }
                _ => None,
            })
            .expect("label backdrop")
    };
    let backdrop = |bold: bool| {
        let mut c = plain(kind);
        c.format.data_label_options = Some(ChartDataLabels {
            fill: ChartSurface { fill: Some(white), ..Default::default() },
            text: ChartTextFormat { bold: Some(bold), ..Default::default() },
            ..Default::default()
        });
        let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
        let (x, y, _, _) = label_at(&prims, "10");
        box_around(&prims, (x, y))
    };
    let normal = backdrop(false);
    let bold = backdrop(true);
    assert!(bold > normal + 0.5, "a bold label needs a wider backdrop: {normal} -> {bold}");
}

#[test]
fn label_typeface_prefers_the_option_and_inherits_the_role() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let mut c = plain(kind);
    c.format.text.insert("data_labels".into(), ChartTextFormat { name: Some("Calibri".into()), ..Default::default() });
    c.format.data_label_options =
        Some(ChartDataLabels { text: ChartTextFormat { name: Some("Aptos".into()), ..Default::default() }, ..Default::default() });
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert_eq!(label_format(&prims, "data_labels").expect("a text style").name.as_deref(), Some("Aptos"));

    c.format.data_label_options = Some(ChartDataLabels::default());
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert_eq!(
        label_format(&prims, "data_labels").expect("a text style").name.as_deref(),
        Some("Calibri"),
        "an unset option typeface inherits the role"
    );
}

#[test]
fn an_opaque_label_fill_chooses_a_readable_text_colour() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let mut c = plain(kind);
    let fill = TEXT;
    c.format.data_label_options = Some(ChartDataLabels { fill: ChartSurface { fill: Some(fill), ..Default::default() }, ..Default::default() });
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let color = label_color(&prims, "data_labels").expect("a text colour");
    assert_ne!(color, fill, "automatic text must contrast with the label fill");
    assert_eq!(color, WHITE);
}

#[test]
fn histogram_counts_ignore_the_observation_number_format() {
    let kind = ChartKind::Histogram;
    let mut d = data(kind, &[1.0, 1.0, 2.0, 3.0]);
    d.series[0].number_format = "$#,##0".into();
    let mut c = plain(kind);
    c.format.data_label_options =
        Some(ChartDataLabels { fill: ChartSurface { fill: Some([255, 255, 255, 255]), ..Default::default() }, ..Default::default() });
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let labels: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "data_labels" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(!labels.is_empty(), "the histogram labels its counts");
    assert!(labels.iter().all(|text| !text.contains('$')), "counts stay unformatted: {labels:?}");
    let counted: usize = labels.iter().filter_map(|text| text.parse::<usize>().ok()).sum();
    assert_eq!(counted, 4, "the bin counts add up to the observations: {labels:?}");
}

#[test]
fn outside_pie_labels_stay_within_the_chart() {
    let kind = ChartKind::Pie;
    let mut d = data(kind, &[1.0, 1.0]);
    d.series[0].name = "A very long series name that would overflow".into();
    let mut c = plain(kind);
    c.format.data_label_options = Some(ChartDataLabels { show_series_name: true, position: Some("outsideEnd".into()), ..Default::default() });
    let prims = render(&c, &d, 400.0, 300.0, &ApproxMeasure);
    let mut seen = 0;
    for p in &prims {
        if let Prim::Text { x, y, text, role, size, bold, .. } = p
            && role == "data_labels"
        {
            seen += 1;
            let half = text.chars().count() as f32 * 0.55 * size * if *bold { 1.1 } else { 1.0 } / 2.0;
            assert!(x - half >= -1.0 && x + half <= 401.0, "{text:?} overflows horizontally at {x}");
            assert!((0.0..=300.0).contains(y), "{text:?} overflows vertically at {y}");
        }
    }
    assert!(seen >= 2, "both slices carry a label: {seen}");
}

#[test]
fn a_filled_legend_uses_a_readable_automatic_text_colour() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let mut c = chart(kind);
    c.title = None;
    c.format.legend.fill = Some([0, 0, 0, 255]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let color = label_color(&prims, "legend").expect("a text colour");
    assert_eq!(color, WHITE, "black legend fill needs light text");
}

#[test]
fn an_automatic_glow_on_an_unfilled_legend_draws() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let mut c = chart(kind);
    c.title = None;
    let plain_count = render(&c, &d, 640.0, 400.0, &ApproxMeasure).len();
    c.format.legend.effects = ChartEffects { glow: Some(ChartGlow { color: None, alpha: Some(50), radius: Some(6.0) }), ..Default::default() };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.len() > plain_count, "the automatic glow emits outlines instead of vanishing");
}

#[test]
fn a_blurred_unfilled_legend_keeps_its_soft_edge_transparent() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let mut c = chart(kind);
    c.title = None;
    c.format.legend.effects =
        ChartEffects { blur: Some(ChartBlur { radius: 1.0 }), soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Image { .. })), "the legend blur rasterises");
    let bands: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Polygon { fill, stroke: None, .. } if fill[3] > 0 => Some(*fill),
            _ => None,
        })
        .collect();
    assert!(bands.is_empty(), "an unfilled legend must not gain grey soft-edge bands: {bands:?}");
}

#[test]
fn a_tiny_display_unit_falls_back_to_unscaled_ticks() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0, 20.0, 30.0]);
    let mut c = plain(kind);
    c.format.y_axis.display_unit = Some(1e-310);
    c.format.y_axis.display_unit_label = true;
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let ticks: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "y_axis" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(!ticks.is_empty(), "the value axis still labels its ticks");
    assert!(ticks.iter().any(|text| *text != "0"), "overflowing divisors must not flatten every tick to 0: {ticks:?}");
}

/// A `no_line` scatter series keeps its markers even when the point count would suppress a line.
#[test]
fn no_line_scatter_keeps_markers_past_the_line_point_limit() {
    let mut c = plain(ChartKind::ScatterLines);
    c.format.series.insert(0, ChartSeriesFormat { no_line: true, ..Default::default() });
    let points: Vec<f64> = (0..501).map(|i| i as f64).collect();
    let mut d = data(ChartKind::ScatterLines, &points);
    d.series[0].x = Some(points.clone().into_iter().map(Some).collect());
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let markers = |points: usize| {
        let mut values: Vec<f64> = (0..points).map(|i| i as f64).collect();
        let mut d = data(ChartKind::ScatterLines, &values);
        d.series[0].x = Some(values.drain(..).map(Some).collect());
        render(&c, &d, 640.0, 400.0, &ApproxMeasure).iter().filter(|p| matches!(p, Prim::Circle { fill: Some(SERIES), .. })).count()
    };
    let dense = markers(501);
    let sparse = markers(400);
    assert!(sparse > 0, "the series draws markers below the line limit");
    assert!(dense >= sparse, "markers survive the 500-point line limit: {dense} vs {sparse}");
    assert!(!prims.iter().any(|p| matches!(p, Prim::Line { color, .. } if *color == SERIES)), "the line stays hidden");
}

/// A marker-only scatter's label legend key follows the marker fill, not a line colour that is
/// never drawn; a connected scatter still uses the line colour.
#[test]
fn scatter_label_keys_follow_the_drawn_series_kind() {
    let red = Rgba::from([255, 0, 0, 255]);
    let renders_key_in_red = |kind: ChartKind, line_width: Option<f32>| {
        let mut c = plain(kind);
        c.data_labels = true;
        c.format.data_label_options = Some(ChartDataLabels { show_legend_key: true, ..Default::default() });
        c.format.series.insert(0, ChartSeriesFormat { line_color: Some(red), line_width, ..Default::default() });
        let d = data(kind, &[10.0, 20.0, 30.0]);
        let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
        assert!(prims.iter().any(|p| matches!(p, Prim::Circle { fill: Some(SERIES), .. })), "the markers stay the series colour");
        prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(f), .. } if *f == red))
    };
    assert!(!renders_key_in_red(ChartKind::Scatter, None), "a marker-only scatter's label key is the marker colour, not the unused line colour");
    assert!(renders_key_in_red(ChartKind::Scatter, Some(1.5)), "a scatter with an explicit line width draws a line and its key is red");
    assert!(renders_key_in_red(ChartKind::ScatterLines, None), "a scatter-lines chart draws its connecting line, so the key is the line colour");
}

/// Bubble charts draw every bubble from the source colour and ignore point fills, so their label
/// legend keys must follow that rendered bubble fill instead of a point override.
#[test]
fn bubble_label_keys_follow_the_rendered_bubble_fill() {
    let red = Rgba::from([255, 0, 0, 255]);
    let mut c = plain(ChartKind::Bubble);
    c.data_labels = true;
    c.format.data_label_options = Some(ChartDataLabels { show_legend_key: true, ..Default::default() });
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            points: [(0, ChartPointFormat { fill_color: Some(red), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        },
    );
    let mut d = data(ChartKind::Bubble, &[10.0, 20.0, 30.0]);
    d.series[0].x = Some(vec![Some(1.0), Some(2.0), Some(3.0)]);
    d.series[0].sizes = Some(vec![Some(1.0), Some(2.0), Some(3.0)]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(f), .. } if *f == red)), "the bubble key ignores the unrendered point fill");
    let key = [SERIES[0], SERIES[1], SERIES[2], 0xC0];
    assert!(prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(f), .. } if *f == key)), "the bubble label key is the rendered bubble fill");
}

/// Bubble legend keys follow the rendered bubble: the source colour at bubble alpha with the
/// bubble outline, ignoring marker overrides that the bubble renderer never applies.
#[test]
fn bubble_legend_keys_match_the_rendered_bubbles() {
    let red = Rgba::from([255, 0, 0, 255]);
    let outline = Rgba::from([0, 128, 0, 255]);
    let mut c = chart(ChartKind::Bubble);
    c.title = None;
    c.legend = LegendPos::Bottom;
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            marker_fill: Some(red),
            marker: Some("square".into()),
            marker_size: Some(12.0),
            line_color: Some(outline),
            line_width: Some(2.0),
            ..Default::default()
        },
    );
    let mut d = data(ChartKind::Bubble, &[]);
    d.series[0].x = Some(vec![]);
    d.series[0].sizes = Some(vec![]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let circles: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Circle { fill, stroke, .. } => Some((*fill, *stroke)),
            _ => None,
        })
        .collect();
    assert_eq!(circles.len(), 1, "an empty bubble series draws only its legend key: {circles:?}");
    assert_eq!(circles[0].0, Some([SERIES[0], SERIES[1], SERIES[2], 0xC0]), "the key uses the rendered bubble fill, not marker_fill");
    assert!(
        matches!(circles[0].1, Some((color, width)) if color == outline && (width - 2.0).abs() < 0.01),
        "the key uses the bubble outline: {:?}",
        circles[0].1
    );
    assert!(!prims.iter().any(|p| matches!(p, Prim::Polygon { .. })), "a marker shape override does not reshape the bubble key");
    assert!(!prims.iter().any(|p| matches!(p, Prim::Circle { fill: Some(fill), .. } if *fill == red)), "no legend key turns marker_fill red");
}

#[test]
fn bubble_outlines_honor_the_series_line_settings() {
    let red = Rgba::from([255, 0, 0, 255]);
    let d = data(ChartKind::Bubble, &[10.0, 20.0, 30.0]);
    let mut c = plain(ChartKind::Bubble);
    c.format.series.insert(0, ChartSeriesFormat { line_color: Some(red), line_width: Some(3.0), ..Default::default() });
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let strokes: Vec<Option<(Rgba, f32)>> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Circle { fill: Some(fill), stroke, .. } if fill[..3] == SERIES[..3] => Some(*stroke),
            _ => None,
        })
        .collect();
    assert!(!strokes.is_empty(), "the bubbles are drawn");
    assert!(
        strokes.iter().all(|stroke| matches!(stroke, Some((color, width)) if *color == red && (*width - 3.0).abs() < 0.01)),
        "the bubble outline uses the configured colour and width: {strokes:?}"
    );

    let mut none = c.clone();
    none.format.series.insert(0, ChartSeriesFormat { no_line: true, ..Default::default() });
    let prims = render(&none, &d, 640.0, 400.0, &ApproxMeasure);
    let strokes: Vec<Option<(Rgba, f32)>> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Circle { fill: Some(fill), stroke, .. } if fill[..3] == SERIES[..3] => Some(*stroke),
            _ => None,
        })
        .collect();
    assert!(!strokes.is_empty(), "the bubbles are drawn without outlines");
    assert!(strokes.iter().all(Option::is_none), "No Outline removes the bubble stroke: {strokes:?}");

    let mut zero = c.clone();
    zero.format.series.insert(0, ChartSeriesFormat { line_color: Some(red), line_width: Some(0.0), ..Default::default() });
    let prims = render(&zero, &d, 640.0, 400.0, &ApproxMeasure);
    let strokes: Vec<Option<(Rgba, f32)>> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Circle { fill: Some(fill), stroke, .. } if fill[..3] == SERIES[..3] => Some(*stroke),
            _ => None,
        })
        .collect();
    assert!(!strokes.is_empty(), "the bubbles are drawn with a zero outline width");
    assert!(strokes.iter().all(Option::is_none), "an explicit zero width suppresses the bubble stroke: {strokes:?}");
}

/// A line series with a zero endpoint still places the smallest positive value inside a
/// logarithmic axis instead of the decade the axis would derive from the zero.
#[test]
fn logarithmic_line_bounds_come_from_the_plotted_values() {
    let mut c = plain(ChartKind::Line);
    c.format.y_axis.logarithmic = true;
    let d = data(ChartKind::Line, &[0.0, 1.0, 1e6]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let ticks: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "y_axis" => Some(text.to_string()),
            _ => None,
        })
        .collect();
    assert!(ticks.iter().any(|t| t == "1"), "the value 1 gets its tick inside the plot: {ticks:?}");
    let numeric: Vec<f64> = ticks.iter().filter_map(|t| t.replace(',', "").parse().ok()).collect();
    assert!(!numeric.is_empty(), "the axis labels its decades: {ticks:?}");
    assert!(numeric.iter().copied().fold(f64::INFINITY, f64::min) <= 1.0, "no decade above the data starts the axis: {numeric:?}");
}

#[test]
fn a_scatter_point_fill_override_tints_its_marker() {
    let mut c = plain(ChartKind::Scatter);
    let blue = Rgba::from([0, 0, 255, 255]);
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            points: [(0u32, ChartPointFormat { fill_color: Some(blue), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        },
    );
    let d = data(ChartKind::Scatter, &[1.0, 2.0, 3.0]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Circle { fill: Some(fill), .. } if *fill == blue)),
        "a colour-only point override reaches a scatter marker"
    );
}

#[test]
fn a_plus_point_colour_survives_a_zero_width_explicit_border() {
    let mut c = plain(ChartKind::LineMarkers);
    let blue = Rgba::from([0, 0, 255, 255]);
    let red = Rgba::from([255, 0, 0, 255]);
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            marker: Some("plus".into()),
            marker_border_color: Some(red),
            marker_border_width: Some(0.0),
            points: [(0u32, ChartPointFormat { fill_color: Some(blue), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        },
    );
    let d = data(ChartKind::LineMarkers, &[1.0, 2.0, 3.0]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Line { color, .. } if *color == blue)), "the fill fallback paints a plus marker");
}

#[test]
fn a_width_only_point_override_thickens_its_segment() {
    let mut c = plain(ChartKind::LineMarkers);
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            points: [(1u32, ChartPointFormat { line_width: Some(5.0), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        },
    );
    let d = data(ChartKind::LineMarkers, &[1.0, 2.0, 3.0]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Line { color, width, .. } if *color == SERIES && (*width - 5.0).abs() < 0.01)),
        "the point's width applies while its colour stays inherited"
    );
}

#[test]
fn a_radar_series_marker_reaches_the_plot() {
    let mut c = plain(ChartKind::Radar);
    c.format.series.insert(0, ChartSeriesFormat { marker: Some("square".into()), ..Default::default() });
    let d = data(ChartKind::Radar, &[1.0, 2.0, 3.0]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Polygon { fill, .. } if *fill == SERIES)),
        "a series-level radar marker is drawn, not just its legend key"
    );
}

#[test]
fn an_outside_point_endpoint_keeps_its_styled_visible_segment() {
    let mut c = plain(ChartKind::LineMarkers);
    c.format.y_axis.minimum = Some(0.0);
    c.format.y_axis.maximum = Some(10.0);
    let blue = Rgba::from([0, 0, 255, 255]);
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            points: [(1u32, ChartPointFormat { line_color: Some(blue), ..Default::default() })].into_iter().collect(),
            ..Default::default()
        },
    );
    let d = data(ChartKind::LineMarkers, &[-5.0, 5.0]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Line { color, .. } if *color == blue)), "the visible part of the segment keeps the point colour");
}

#[test]
fn an_extreme_scatter_segment_is_clipped_before_narrowing() {
    let mut c = plain(ChartKind::ScatterLines);
    c.format.x_axis.minimum = Some(-1.0);
    c.format.x_axis.maximum = Some(1.0);
    c.format.y_axis.minimum = Some(0.0);
    c.format.y_axis.maximum = Some(1.0);
    let mut d = data(ChartKind::ScatterLines, &[0.0, 0.5]);
    d.series[0].x = Some(vec![Some(-1e100), Some(1e100)]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Line { color, .. } if *color == SERIES)), "the visible crossing survives f32 narrowing");
}

#[test]
fn an_unrenderable_legend_gradient_falls_back_to_the_solid_fill_for_contrast() {
    let kind = ChartKind::ColumnClustered;
    let d = data(kind, &[10.0]);
    let mut c = chart(kind);
    c.title = None;
    let mut gradient = gridcraft_model::ChartGradient::two_stop([0, 0, 0, 255], [0, 0, 0, 255]);
    gradient.path = Some(gridcraft_model::ChartGradientPath::Circle);
    c.format.legend.gradient = Some(gradient);
    c.format.legend.fill = Some([255, 255, 255, 255]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let color = label_color(&prims, "legend").expect("a text colour");
    assert_ne!(color, WHITE, "white legend fill needs dark text when the stored radial gradient cannot render: {color:?}");
}

#[test]
fn a_radar_square_marker_keeps_its_marker_fill_when_the_series_fill_is_overridden() {
    let mut c = plain(ChartKind::Radar);
    c.format.series.insert(0, ChartSeriesFormat { marker: Some("square".into()), fill_color: Some([255, 0, 0, 255]), ..Default::default() });
    let d = data(ChartKind::Radar, &[1.0, 2.0, 3.0]);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let squares: Vec<Rgba> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Polygon { pts, fill, .. } if pts.len() == 4 => Some(*fill),
            _ => None,
        })
        .collect();
    assert!(!squares.is_empty(), "the radar series draws square markers");
    assert!(squares.iter().all(|fill| *fill == SERIES), "polygon markers keep their resolved fill, not the area fill override: {squares:?}");
}
