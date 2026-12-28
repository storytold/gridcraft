use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartKind, ChartPointLabels, ChartSurface, Color, LegendPos, Series, SparklineKind, Style, Workbook,
};

use crate::render::MAX_MARKERS;
use crate::*;

mod budget;
mod cartesian_review;
mod data_table;
mod effects;
mod ownership;
mod picture;

const ALL_KINDS: [ChartKind; 29] = [
    ChartKind::ColumnClustered,
    ChartKind::ColumnStacked,
    ChartKind::ColumnStacked100,
    ChartKind::BarClustered,
    ChartKind::BarStacked,
    ChartKind::BarStacked100,
    ChartKind::Line,
    ChartKind::LineMarkers,
    ChartKind::LineStacked,
    ChartKind::LineStacked100,
    ChartKind::LineStacked100Markers,
    ChartKind::Pie,
    ChartKind::Doughnut,
    ChartKind::Area,
    ChartKind::AreaStacked,
    ChartKind::AreaStacked100,
    ChartKind::Scatter,
    ChartKind::ScatterLines,
    ChartKind::Bubble,
    ChartKind::Radar,
    ChartKind::Histogram,
    ChartKind::Pareto,
    ChartKind::Waterfall,
    ChartKind::Funnel,
    ChartKind::Treemap,
    ChartKind::Sunburst,
    ChartKind::BoxWhisker,
    ChartKind::Stock,
    ChartKind::Combo,
];

fn chart(kind: ChartKind) -> Chart {
    Chart {
        id: 1,
        kind,
        anchor: Anchor::default(),
        title: Some("Quarterly Sales".into()),
        series: vec![],
        legend: LegendPos::Bottom,
        data_labels: true,
        data_table: None,
        gridlines: true,
        style: 0,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: Some("Quarter".into()),
        y_title: Some("Revenue".into()),
        source: None,
        by_rows: false,
        pivot: None,
        format: Default::default(),
    }
}

#[test]
fn line_labels_exclude_points_outside_manual_axis_bounds() {
    let mut c = chart(ChartKind::LineMarkers);
    c.format.y_axis.minimum = Some(0.0);
    c.format.y_axis.maximum = Some(10.0);
    let data = ChartData {
        categories: ["Below", "Visible", "Above"].map(String::from).to_vec(),
        series: vec![series("Values", &[-1234.0, 5.0, 5678.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let labels: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "data_labels" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(labels, ["$5"]);
}

#[test]
fn a_tiny_manual_span_keeps_the_visible_line_segment() {
    // 1 over a span of 1e-100 has a raw fraction of 1e100: as f32 that is infinity, and a
    // non-finite endpoint used to discard the whole segment instead of clipping it to the axis.
    for kind in [ChartKind::Line, ChartKind::ScatterLines] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.x_title = None;
        c.y_title = None;
        c.data_labels = false;
        let plot_color = [1, 2, 3, 255];
        c.format.plot_area.fill = Some(plot_color);
        c.format.y_axis.minimum = Some(0.0);
        c.format.y_axis.maximum = Some(1e-100);
        if kind == ChartKind::ScatterLines {
            c.format.x_axis.minimum = Some(0.0);
            c.format.x_axis.maximum = Some(1.0);
        }
        let mut s = series("S", &[0.0, 1.0], [10, 20, 30, 255], kind);
        if kind == ChartKind::ScatterLines {
            s.x = Some(vec![Some(0.0), Some(1.0)]);
        }
        let data = ChartData { categories: ["A".into(), "B".into()].to_vec(), series: vec![s], ..Default::default() };
        let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
        let (px, py, pw, ph) = prims
            .iter()
            .find_map(|p| match p {
                Prim::Rect { x, y, w, h, fill: Some(fill), .. } if *fill == plot_color => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .expect("plot bounds");
        let lines: Vec<_> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Line { color, pts, .. } if *color == [10, 20, 30, 255] => Some(pts),
                _ => None,
            })
            .collect();
        assert!(!lines.is_empty(), "{kind:?}: the visible part of the line must be drawn");
        for pts in &lines {
            assert!(pts.len() >= 2, "{kind:?}: {pts:?}");
            assert!(pts.iter().all(|q| q[0].is_finite() && q[1].is_finite()), "{kind:?}: {pts:?}");
            assert!(
                pts.iter().all(|q| q[0] >= px - 0.5 && q[0] <= px + pw + 0.5 && q[1] >= py - 0.5 && q[1] <= py + ph + 0.5),
                "{kind:?}: {pts:?} must be clipped to ({px}, {py}, {pw}, {ph})"
            );
        }
    }
}

#[test]
fn fixed_order_chart_labels_stay_aligned_when_reversal_is_requested() {
    for kind in [ChartKind::Histogram, ChartKind::Waterfall, ChartKind::BoxWhisker, ChartKind::Stock] {
        let mut c = chart(kind);
        let data = sample(kind);
        let before = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
        c.format.x_axis.reversed = true;
        assert_eq!(before, render(&c, &data, 640.0, 400.0, &ApproxMeasure), "{kind:?}");
    }
}

#[test]
fn logarithmic_axes_keep_fractional_decades_in_rendered_general_labels() {
    for kind in [ChartKind::Line, ChartKind::ScatterLines, ChartKind::ColumnClustered] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.data_labels = false;
        let axis = gridcraft_model::ChartAxis { minimum: Some(0.001), maximum: Some(1.0), logarithmic: true, ..Default::default() };
        c.format.y_axis = axis.clone();
        if kind == ChartKind::ScatterLines {
            c.format.x_axis = axis;
        }
        let mut values = series("Values", &[0.001, 0.01, 0.1, 1.0], [12, 34, 56, 255], kind);
        values.number_format = "General".into();
        values.x = Some(values.values.clone());
        let data = ChartData { categories: vec!["A".into(), "B".into(), "C".into(), "D".into()], series: vec![values], ..Default::default() };
        let primitives = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
        let labels: Vec<_> = primitives
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Text { role, text, .. } if role == "y_axis" => Some(text.as_str()),
                _ => None,
            })
            .collect();
        for expected in ["0.001", "0.01", "0.1", "1"] {
            assert!(labels.contains(&expected), "{kind:?}: missing {expected} in {labels:?}");
        }
        assert!(!labels.contains(&"0"), "positive logarithmic ticks must never be labelled zero");
        if kind == ChartKind::ScatterLines {
            let x_labels: Vec<_> = primitives
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Text { role, text, .. } if role == "x_axis" => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            for expected in ["0.001", "0.01", "0.1", "1"] {
                assert!(x_labels.contains(&expected), "logarithmic X axis: {x_labels:?}");
            }
        }
    }
}

/// A backward forecast reaches below the smallest plotted value; on a log axis that bound is still
/// positive and has to be kept, so the axis and the trendline start where the forecast reaches
/// instead of snapping back to the smallest plotted value.
#[test]
fn a_logarithmic_scatter_axis_keeps_a_positive_forecast_lower_bound() {
    let mut c = chart(ChartKind::Scatter);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.format.x_axis.logarithmic = true;
    c.format.x_axis.number_format = Some("General".into());
    let mut values = series("Values", &[100.0, 1000.0], [12, 34, 56, 255], ChartKind::Scatter);
    values.number_format = "General".into();
    values.x = Some(vec![Some(100.0), Some(1000.0)]);
    values.trendlines = vec![TrendlineData { spec: Trendline { backward: 99.0, ..Trendline::default() }, color: [1, 2, 3, 255] }];
    let data = ChartData { categories: vec!["A".into(), "B".into()], series: vec![values], ..Default::default() };
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let x_labels: Vec<&str> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { role, text, .. } if role == "x_axis" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let below_the_series = x_labels.iter().filter_map(|l| l.parse::<f64>().ok()).any(|v| v < 100.0);
    assert!(below_the_series, "the forecast bound below the series is on the axis: {x_labels:?}");
}

#[test]
fn logarithmic_stacked_line_uses_positive_accumulated_tops() {
    let kind = ChartKind::LineStacked;
    let mut c = chart(kind);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.x_title = None;
    c.y_title = None;
    c.format.y_axis.logarithmic = true;
    let top_color = [25, 107, 36, 255];
    let mut negative = series("Negative", &[-100.0, -100.0], [20, 96, 130, 255], kind);
    negative.number_format = "General".into();
    let data = ChartData {
        categories: ["A", "B"].map(String::from).to_vec(),
        series: vec![negative, series("Top", &[100.5, 200.0], top_color, kind)],
        ..Default::default()
    };

    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let y_labels: Vec<_> = prims
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text { role, text, .. } if role == "y_axis" => Some(text.as_str()),
            _ => None,
        })
        .collect();

    assert!(y_labels.contains(&"0.1"), "the positive stacked top at 0.5 must set a low enough log bound: {y_labels:?}");
    assert!(
        prims.iter().any(|primitive| matches!(primitive, Prim::Line { color, pts, .. } if *color == top_color && pts.len() == 2)),
        "the visible positive stacked line should be rendered"
    );
    assert_sane(&prims, 640.0, 400.0);
}

#[test]
fn logarithmic_stacked_100_axis_keeps_the_smallest_positive_share() {
    let kind = ChartKind::LineStacked100;
    let mut c = chart(kind);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.y_title = None;
    c.format.y_axis.logarithmic = true;
    let tiny_color = [220, 30, 40, 255];
    let data = ChartData {
        categories: vec!["A".into(), "B".into()],
        series: vec![series("Tiny", &[1.0, 1.0], tiny_color, kind), series("Large", &[1_000_000.0, 1_000_000.0], [20, 80, 180, 255], kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|primitive| matches!(primitive, Prim::Line { color, pts, .. } if *color == tiny_color && pts.len() >= 2)),
        "the 1e-6 normalized series should remain visible on the automatic logarithmic axis"
    );
}

#[test]
fn logarithmic_area_chart_omits_non_positive_values() {
    let mut c = chart(ChartKind::Area);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.format.y_axis.minimum = Some(0.1);
    c.format.y_axis.maximum = Some(10.0);
    c.format.y_axis.logarithmic = true;
    let color = [12, 34, 56, 255];
    let data = ChartData {
        categories: vec!["Invalid 1".into(), "Invalid 2".into()],
        series: vec![series("Values", &[-2.0, -4.0], color, c.kind)],
        ..Default::default()
    };

    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);

    assert!(!prims.iter().any(|primitive| matches!(primitive, Prim::Polygon { fill, .. } if *fill == color)));
}

#[test]
fn logarithmic_area_chart_keeps_positive_runs_around_invalid_values() {
    let mut c = chart(ChartKind::Area);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.format.y_axis.minimum = Some(0.1);
    c.format.y_axis.maximum = Some(10.0);
    c.format.y_axis.logarithmic = true;
    let color = [12, 34, 56, 255];
    let data = ChartData {
        categories: vec!["Valid 1".into(), "Negative".into(), "Missing".into(), "Valid 2".into()],
        series: vec![SeriesData { values: vec![Some(1.0), Some(-2.0), None, Some(4.0)], color, kind: c.kind, ..Default::default() }],
        ..Default::default()
    };

    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let areas: Vec<_> = prims
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Polygon { pts, fill, .. } if *fill == color => Some(pts),
            _ => None,
        })
        .collect();
    assert_eq!(areas.len(), 2, "positive runs should be rendered separately");
    assert!(areas.iter().all(|pts| pts.iter().all(|p| p[0].is_finite() && p[1].is_finite())));
}

#[test]
fn logarithmic_area_and_column_charts_use_positive_baselines() {
    let color = [12, 34, 56, 255];
    for (kind, is_area) in [(ChartKind::Area, true), (ChartKind::ColumnClustered, false)] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.x_title = None;
        c.y_title = None;
        c.format.y_axis.minimum = Some(0.1);
        c.format.y_axis.maximum = Some(10.0);
        c.format.y_axis.logarithmic = true;
        let data = ChartData {
            categories: vec!["A".into(), "B".into(), "C".into()],
            series: vec![series("Values", &[1.0, 4.0, 9.0], color, kind)],
            ..Default::default()
        };

        let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);

        if is_area {
            assert!(
                prims.iter().any(|primitive| matches!(primitive, Prim::Polygon { pts, fill, .. } if *fill == color && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()))),
                "positive area values should render against the positive logarithmic minimum"
            );
        } else {
            assert!(
                prims.iter().any(|primitive| matches!(primitive, Prim::Rect { w, h, fill: Some(fill), .. } if *fill == color && w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)),
                "positive columns should render against the positive logarithmic minimum"
            );
        }
    }
}

#[test]
fn chart_overlay_and_equation_positions_move_only_the_annotation() {
    let mut c = chart(ChartKind::ScatterLines);
    let mut data = sample(c.kind);
    data.series[0].trendlines.push(TrendlineData { spec: Trendline { display_equation: true, ..Default::default() }, color: [1, 2, 3, 255] });
    c.format.legend_overlay = true;
    c.format.legend_position = Some([0.3, 0.25]);
    c.format.trendline_label_position = Some([0.15, 0.7]);
    let before = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    c.format.legend_position = Some([0.6, 0.5]);
    c.format.trendline_label_position = Some([0.4, 0.2]);
    let after = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let labels = |p: &[Prim], wanted: &str| {
        p.iter()
            .filter_map(|p| match p {
                Prim::Text { x, y, role, .. } if role == wanted => Some((*x, *y)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_ne!(labels(&before, "legend"), labels(&after, "legend"));
    assert_ne!(labels(&before, "trendline"), labels(&after, "trendline"));
    assert_eq!(labels(&before, "x_axis"), labels(&after, "x_axis"));
    assert_sane(&after, 640.0, 400.0);
}

#[test]
fn chart_legend_uses_series_marker_style() {
    let mut c = chart(ChartKind::ScatterLines);
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { marker: Some("square".into()), marker_size: Some(18.0), ..Default::default() });
    let data = sample(ChartKind::ScatterLines);
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p,Prim::Polygon {pts,fill,..} if pts.len()==4 && *fill==data.series[0].color && pts.iter().all(|p|p[1]>350.0)))
    );
}

#[test]
fn chart_category_legends_use_the_resolved_slice_fill() {
    for kind in [ChartKind::Pie, ChartKind::Doughnut, ChartKind::Treemap, ChartKind::Sunburst, ChartKind::Waterfall] {
        for pos in [LegendPos::Top, LegendPos::Bottom, LegendPos::Left, LegendPos::Right] {
            let mut c = chart(kind);
            c.legend = pos;
            let data = sample(kind);
            let before = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
            let swatches: Vec<_> = before
                .iter()
                .filter_map(|p| match p {
                    Prim::Rect { fill: Some(fill), stroke: None, .. } => Some(*fill),
                    _ => None,
                })
                .collect();
            if kind != ChartKind::Waterfall {
                assert_eq!(swatches, legend_entries(&c, &data).iter().map(|e| e.1).collect::<Vec<_>>());
            }
            c.format.series.insert(
                0,
                gridcraft_model::ChartSeriesFormat {
                    fill_color: Some([255, 0, 128, 255]),
                    border_width: Some(4.0),
                    marker_size: Some(36.0),
                    ..Default::default()
                },
            );
            let after = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
            let swatch = after.iter().find_map(|p| match p {
                Prim::Rect { fill: Some(fill), stroke: None, .. } => Some(*fill),
                _ => None,
            });
            let expected = if kind == ChartKind::Waterfall { swatches.first().copied() } else { Some([255, 0, 128, 255]) };
            assert_eq!(swatch, expected, "{kind:?} {pos:?}: the legend key follows the effective series fill");
        }
    }
}

#[test]
fn reversed_category_gridlines_follow_the_sampled_category_labels() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.format.x_axis.reversed = true;
    c.format.vertical_gridlines = true;
    let grid_color = [3, 7, 11, 255];
    c.format.vertical_gridline.color = Some(grid_color);
    let categories: Vec<String> = (0..12).map(|index| format!("Long category label {index}")).collect();
    let values: Vec<f64> = (0..12).map(f64::from).collect();
    let data = ChartData { categories, series: vec![series("Values", &values, [80, 90, 100, 255], c.kind)], ..Default::default() };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let label_x: Vec<f32> = prims
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text { role, x, .. } if role == "x_axis" => Some(*x),
            _ => None,
        })
        .collect();
    let grid_x: Vec<f32> = prims
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Line { pts, color, .. } if *color == grid_color && pts.len() == 2 && (pts[0][0] - pts[1][0]).abs() < 0.01 => Some(pts[0][0]),
            _ => None,
        })
        .collect();
    assert!(!label_x.is_empty(), "the long labels should exercise category thinning");
    assert_eq!(grid_x.len(), label_x.len());
    for x in label_x {
        assert!(grid_x.iter().any(|line_x| (x - line_x).abs() < 0.01), "no category gridline at sampled label x={x}");
    }
}

#[test]
fn reversed_bar_category_gridlines_follow_the_sampled_category_labels() {
    let mut c = chart(ChartKind::BarClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.format.y_axis.reversed = true;
    c.format.vertical_gridlines = true;
    let grid_color = [3, 7, 11, 255];
    c.format.horizontal_gridline.color = Some(grid_color);
    let categories: Vec<String> = (0..36).map(|index| format!("Category {index}")).collect();
    let category_count = categories.len();
    let values: Vec<f64> = (0..36).map(f64::from).collect();
    let data = ChartData { categories, series: vec![series("Values", &values, [80, 90, 100, 255], c.kind)], ..Default::default() };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let label_y: Vec<f32> = prims
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Text { role, y, .. } if role == "y_axis" => Some(*y),
            _ => None,
        })
        .collect();
    let grid_y: Vec<f32> = prims
        .iter()
        .filter_map(|primitive| match primitive {
            Prim::Line { pts, color, .. } if *color == grid_color && pts.len() == 2 && (pts[0][1] - pts[1][1]).abs() < 0.01 => Some(pts[0][1]),
            _ => None,
        })
        .collect();
    assert!(!label_y.is_empty(), "category labels must actually be rendered before checking their count");
    assert!(label_y.len() < category_count, "the tall category list should exercise label thinning");
    assert_eq!(grid_y.len(), label_y.len());
    for y in label_y {
        assert!(grid_y.iter().any(|line_y| (y - line_y).abs() < 0.01), "no category gridline at sampled label y={y}");
    }
}

#[test]
fn chart_text_roles_keep_axis_titles_independent_from_tick_labels() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.format.text.insert("x_axis".into(), gridcraft_model::ChartTextFormat { size: Some(16.0), ..Default::default() });
    c.format.text.insert("x_axis_title".into(), gridcraft_model::ChartTextFormat { size: Some(24.0), ..Default::default() });
    let prims = render(&c, &sample(ChartKind::ColumnClustered), 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p,Prim::Text {role,size,..} if role=="x_axis" && *size==16.0)));
    assert!(prims.iter().any(|p| matches!(p,Prim::Text {role,size,..} if role=="y_axis" && *size==9.0)));
    assert!(prims.iter().any(|p| matches!(p,Prim::Text {role,size,..} if role=="x_axis_title" && *size==24.0)));
}

#[test]
fn a_caps_role_draws_its_text_uppercased() {
    let mut c = chart(ChartKind::ColumnClustered);
    for role in ["title", "legend", "x_axis_title", "y_axis_title", "x_axis"] {
        c.format.text.insert(role.into(), gridcraft_model::ChartTextFormat { caps: Some(true), ..Default::default() });
    }
    let data = ChartData {
        categories: ["alpha", "beta", "gamma"].map(String::from).to_vec(),
        series: vec![series("north", &[1.0, 2.0, 3.0], [20, 96, 130, 255], ChartKind::ColumnClustered)],
        ..Default::default()
    };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let drawn = |role: &str| {
        prims.iter().find_map(|p| match p {
            Prim::Text { text, role: actual, .. } if actual == role => Some(text.clone()),
            _ => None,
        })
    };
    assert_eq!(drawn("title").as_deref(), Some("QUARTERLY SALES"));
    assert_eq!(drawn("x_axis_title").as_deref(), Some("QUARTER"));
    assert_eq!(drawn("y_axis_title").as_deref(), Some("REVENUE"));
    assert_eq!(drawn("legend").as_deref(), Some("NORTH"));
    assert_eq!(drawn("x_axis").as_deref(), Some("ALPHA"));
}

#[test]
fn chart_noncartesian_categories_and_axes_keep_distinct_text_roles() {
    for kind in [ChartKind::Radar, ChartKind::Funnel, ChartKind::Treemap, ChartKind::Sunburst] {
        let mut c = chart(kind);
        c.legend = LegendPos::None;
        c.format.text.insert("chart".into(), gridcraft_model::ChartTextFormat { italic: Some(true), ..Default::default() });
        for (role, size, color) in [("x_axis", 7.0, [10, 20, 30, 255]), ("y_axis", 13.0, [30, 20, 10, 255]), ("data_labels", 20.0, [255; 4])] {
            c.format.text.insert(role.into(), gridcraft_model::ChartTextFormat { size: Some(size), color: Some(color), ..Default::default() });
        }
        let data = ChartData {
            categories: ["A", "B", "C"].map(String::from).to_vec(),
            series: vec![series("Values", &[6.0, 4.0, 2.0], [20, 96, 130, 255], kind)],
            ..Default::default()
        };
        for labels in [true, false] {
            c.data_labels = labels;
            let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
            for category in &data.categories {
                let p = prims.iter().find(|p| matches!(p, Prim::Text { text, .. } if text == category)).expect("category remains visible");
                if let Prim::Text { role, size, color, format, .. } = p {
                    assert_eq!(role, "x_axis", "{kind:?}");
                    assert_eq!(*size, 7.0);
                    assert_eq!(*color, [10, 20, 30, 255]);
                    assert_eq!(**format, c.format.text_style("x_axis"));
                }
            }
            let values: Vec<_> = prims.iter().filter(|p| matches!(p, Prim::Text { role, .. } if role == "data_labels")).collect();
            assert_eq!(values.len(), if labels && matches!(kind, ChartKind::Funnel | ChartKind::Treemap) { 3 } else { 0 });
            assert!(values.iter().all(|p| matches!(p, Prim::Text { size, color, .. } if *size == 20.0 && *color == [255; 4])));
            if kind == ChartKind::Radar {
                let ticks: Vec<_> = prims.iter().filter(|p| matches!(p, Prim::Text { role, .. } if role == "y_axis")).collect();
                assert!(!ticks.is_empty());
                assert!(ticks.iter().all(|p| matches!(p, Prim::Text { size, color, format, .. }
                    if *size == 13.0 && *color == [30, 20, 10, 255] && **format == c.format.text_style("y_axis"))));
            }
        }
    }
}

#[test]
fn chart_axis_titles_fit_using_effective_font_sizes() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = Some("Horizontal axis title ".repeat(12));
    c.y_title = Some("Vertical axis title ".repeat(12));
    // The horizontal title inherits the whole-chart size; the vertical title overrides it.
    c.format.text.insert("chart".into(), gridcraft_model::ChartTextFormat { size: Some(24.0), ..Default::default() });
    c.format.text.insert("y_axis_title".into(), gridcraft_model::ChartTextFormat { size: Some(32.0), ..Default::default() });
    let prims = render(&c, &sample(c.kind), 320.0, 280.0, &ApproxMeasure);
    for (wanted, expected_size, available) in [("x_axis_title", 24.0, 300.0), ("y_axis_title", 32.0, 260.0 - (32.0 * 1.4 + 2.0))] {
        let p = prims.iter().find(|p| matches!(p, Prim::Text { role, .. } if role == wanted)).expect("axis title");
        if let Prim::Text { text, size, bold, .. } = p {
            assert_eq!(*size, expected_size);
            assert!(text.ends_with('…'));
            assert!(ApproxMeasure.text_width(text, *size, *bold) <= available, "{wanted}: {p:?}");
        }
    }
}

#[test]
fn styled_data_labels_fit_their_painted_style() {
    let long = ["ABCDEFGHIJKLMNOP", "QRSTUVWXYZABCDEF", "GHIJKLMNOPQRSTUV", "WXYZABCDEFGHIJKL"];
    let style = || gridcraft_model::ChartTextFormat { size: Some(36.0), bold: Some(true), ..Default::default() };
    let options = || ChartDataLabels { show_value: false, show_category_name: true, ..Default::default() };
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.format.text.insert("data_labels".into(), style());
        c.format.data_label_options = Some(options());
        let cats: Vec<String> = (0..8).map(|j| long[j % long.len()].to_string()).collect();
        let data = ChartData { categories: cats, series: vec![series("Values", &[1.0; 8], [20, 96, 130, 255], kind)], ..Default::default() };
        let prims = render(&c, &data, 300.0, 220.0, &ApproxMeasure);
        let labels: Vec<_> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { role, text, size, bold, .. } if role == "data_labels" => Some((text, *size, *bold)),
                _ => None,
            })
            .collect();
        assert_eq!(labels.len(), 8, "{kind:?}");
        for (text, size, bold) in labels {
            assert!(text.ends_with('…'), "{kind:?} fits the label: {text}");
            assert_eq!(size, 36.0, "{kind:?}");
            assert!(ApproxMeasure.text_width(text, size, bold) <= 150.0, "{kind:?} painted width fits: {text}");
        }
    }

    let mut c = chart(ChartKind::Treemap);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.text.insert("data_labels".into(), style());
    c.format.data_label_options = Some(options());
    let data = ChartData {
        categories: vec!["ABCDEFGHIJKLMNOP".into()],
        series: vec![series("t", &[10.0], [10, 20, 30, 255], ChartKind::Treemap)],
        ..Default::default()
    };
    let prims = render(&c, &data, 300.0, 220.0, &ApproxMeasure);
    let (text, size, bold) = prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { role, text, size, bold, .. } if role == "data_labels" => Some((text, *size, *bold)),
            _ => None,
        })
        .expect("treemap data label");
    assert!(text.ends_with('…'), "treemap fits the label: {text}");
    assert_eq!(size, 36.0);
    assert!(ApproxMeasure.text_width(text, size, bold) <= 292.0, "treemap painted width fits: {text}");
}

/// An outside label whose painted height (including its backdrop) exceeds the chart inset is
/// rejected instead of being centered with a clipped backdrop and oversized text.
#[test]
fn outside_labels_whose_painted_height_does_not_fit_are_not_drawn() {
    let data = |kind| ChartData {
        categories: ["A".to_string(), "B".to_string()].to_vec(),
        series: vec![series("Share", &[50.0, 50.0], [20, 96, 130, 255], kind)],
        ..Default::default()
    };
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.data_labels = true;
        c.format.text.insert("data_labels".into(), gridcraft_model::ChartTextFormat { size: Some(36.0), ..Default::default() });
        c.format.data_label_options = Some(ChartDataLabels {
            position: Some("outsideEnd".into()),
            fill: ChartSurface { fill: Some([9, 8, 7, 255]), ..Default::default() },
            ..Default::default()
        });
        let short = render(&c, &data(kind), 600.0, 30.0, &ApproxMeasure);
        assert!(
            !short.iter().any(|p| matches!(p, Prim::Text { role, .. } if role == "data_labels")),
            "{kind:?}: no 36 pt label fits a 30 pt-high chart inset: {short:?}"
        );
        assert!(
            !short.iter().any(|p| matches!(p, Prim::Rect { fill: Some([9, 8, 7, 255]), .. })),
            "{kind:?}: no clipped backdrop is queued: {short:?}"
        );
        let tall = render(&c, &data(kind), 600.0, 320.0, &ApproxMeasure);
        assert!(tall.iter().any(|p| matches!(p, Prim::Text { role, .. } if role == "data_labels")), "{kind:?}: labels draw when height fits");
    }
}

/// Outside labels whose legend-key swatch cannot fit are dropped instead of crossing the chart
/// boundary; key-only labels keep drawing when their swatch fits.
#[test]
fn outside_labels_whose_swatch_cannot_fit_are_not_drawn() {
    let data = |kind| ChartData {
        categories: ["A", "B"].map(String::from).to_vec(),
        series: vec![series("Share", &[50.0, 50.0], [20, 96, 130, 255], kind)],
        ..Default::default()
    };
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.data_labels = true;
        c.format.text.insert("data_labels".into(), gridcraft_model::ChartTextFormat { size: Some(72.0), ..Default::default() });
        c.format.data_label_options = Some(ChartDataLabels { position: Some("outsideEnd".into()), show_legend_key: true, ..Default::default() });
        let prims = render(&c, &data(kind), 40.0, 100.0, &ApproxMeasure);
        assert!(
            !prims.iter().any(|p| matches!(p, Prim::Rect { w, h, .. } if (w - h).abs() < 0.01 && *w > 10.0)),
            "{kind:?}: a swatch that cannot fit the inset is not queued: {prims:?}"
        );
    }
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.data_labels = true;
        c.format.data_label_options =
            Some(ChartDataLabels { position: Some("outsideEnd".into()), show_value: false, show_legend_key: true, ..Default::default() });
        let prims = render(&c, &data(kind), 400.0, 300.0, &ApproxMeasure);
        let swatches =
            prims.iter().filter(|p| matches!(p, Prim::Rect { w, h, stroke: None, .. } if (w - h).abs() < 0.01 && *w > 1.0 && *w < 10.0)).count();
        assert_eq!(swatches, 2, "{kind:?}: key-only labels keep their fitting swatches: {prims:?}");
        assert!(
            !prims.iter().any(|p| matches!(p, Prim::Text { role, .. } if role == "data_labels")),
            "{kind:?}: key-only labels draw no text: {prims:?}"
        );
    }
}

/// A treemap label is checked against its painted style: the effective label height (with the
/// backdrop's padding) and the fitted width including the legend-key swatch.
#[test]
fn treemap_data_labels_check_the_painted_size_and_swatch() {
    let one = || ChartData {
        categories: vec!["A".into()],
        series: vec![series("t", &[10.0], [20, 96, 130, 255], ChartKind::Treemap)],
        ..Default::default()
    };
    let tree = |w: f32, h: f32, options: ChartDataLabels, size: Option<f32>| {
        let mut c = chart(ChartKind::Treemap);
        c.title = None;
        c.legend = LegendPos::None;
        c.data_labels = true;
        if let Some(size) = size {
            c.format.text.insert("data_labels".into(), gridcraft_model::ChartTextFormat { size: Some(size), ..Default::default() });
        }
        c.format.data_label_options = Some(options);
        render(&c, &one(), w, h, &ApproxMeasure)
    };
    // A 41 pt-high tile is too short for a 36 pt label whose backdrop starts 16.6 pt down and is
    // 48.8 pt high.
    let prims = tree(
        300.0,
        45.0,
        ChartDataLabels { fill: ChartSurface { fill: Some([9, 8, 7, 255]), ..Default::default() }, ..Default::default() },
        Some(36.0),
    );
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Text { role, .. } if role == "data_labels")),
        "the styled label does not fit a 41 pt tile: {prims:?}"
    );
    assert!(!prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some([9, 8, 7, 255]), .. })), "no backdrop is drawn: {prims:?}");

    // A narrow tile cannot fit a 36 pt key swatch even after all text is fitted away.
    let key_only = ChartDataLabels { show_value: false, show_legend_key: true, ..Default::default() };
    let narrow = tree(30.0, 200.0, key_only.clone(), Some(36.0));
    assert!(
        !narrow
            .iter()
            .any(|p| matches!(p, Prim::Rect { w, h, fill: Some(fill), .. } if (w - h).abs() < 0.01 && *w > 10.0 && *fill == [20, 96, 130, 255])),
        "a swatch wider than the tile is not drawn: {narrow:?}"
    );
    // The same key-only label fits a wide tile and still draws its swatch.
    let wide = tree(100.0, 200.0, key_only, Some(36.0));
    assert!(
        wide.iter().any(|p| matches!(p, Prim::Rect { w, h, .. } if (w - h).abs() < 0.01 && (*w - 30.6).abs() < 0.01)),
        "a key-only label whose swatch fits is drawn: {wide:?}"
    );
}

/// The treemap value label starts below the category as painted: a 36 pt axis font pushes the
/// value down instead of overlapping it at the default 9 pt line height.
#[test]
fn treemap_value_label_starts_below_the_painted_category_font() {
    let mut c = chart(ChartKind::Treemap);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = true;
    c.format.text.insert("x_axis".into(), gridcraft_model::ChartTextFormat { size: Some(36.0), ..Default::default() });
    let data =
        ChartData { categories: vec!["A".into()], series: vec![series("t", &[10.0], [20, 96, 130, 255], ChartKind::Treemap)], ..Default::default() };
    let prims = render(&c, &data, 300.0, 300.0, &ApproxMeasure);
    let text_pos = |role: &str| {
        prims.iter().find_map(|p| match p {
            Prim::Text { role: r, y, .. } if r == role => Some(*y),
            _ => None,
        })
    };
    let category_y = text_pos("x_axis").expect("treemap category label");
    let value_y = text_pos("data_labels").expect("treemap value label");
    assert!(value_y >= category_y + 36.0 * 1.4 - 0.01, "the value starts below the 36 pt category: category_y={category_y} value_y={value_y}");
}
#[test]
fn an_outside_label_fitting_the_inset_height_exactly_is_centered() {
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = Some("T".into());
        c.legend = LegendPos::None;
        c.data_labels = true;
        c.format.text.insert("title".into(), gridcraft_model::ChartTextFormat { size: Some(4.0), ..Default::default() });
        c.format.text.insert("data_labels".into(), gridcraft_model::ChartTextFormat { size: Some(29.0), ..Default::default() });
        c.format.data_label_options = Some(ChartDataLabels { position: Some("outsideEnd".into()), ..Default::default() });
        let data = ChartData {
            categories: vec!["A".into(), "B".into()],
            series: vec![series("Share", &[50.0, 50.0], [20, 96, 130, 255], kind)],
            ..Default::default()
        };
        let prims = render(&c, &data, 600.0, 50.97826, &ApproxMeasure);
        let labels: Vec<_> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { role, y, .. } if role == "data_labels" => Some(*y),
                _ => None,
            })
            .collect();
        assert!(!labels.is_empty(), "{kind:?}: the exactly fitting outside label is drawn");
        assert!(labels.iter().all(|y| y.is_finite()), "{kind:?}: label y is finite: {labels:?}");
    }
}

#[test]
fn treemap_category_fits_the_capitalized_painted_text() {
    let mut c = chart(ChartKind::Treemap);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.format.text.insert("x_axis".into(), gridcraft_model::ChartTextFormat { size: Some(9.0), caps: Some(true), ..Default::default() });
    let data = ChartData {
        categories: vec!["ß".repeat(10)],
        series: vec![series("t", &[10.0], [20, 96, 130, 255], ChartKind::Treemap)],
        ..Default::default()
    };
    let prims = render(&c, &data, 100.0, 100.0, &ApproxMeasure);
    let (text, size) = prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { role, text, size, .. } if role == "x_axis" => Some((text.clone(), *size)),
            _ => None,
        })
        .expect("treemap category label");
    assert!(text.ends_with('…'), "the capitalized text is fitted: {text}");
    assert!(ApproxMeasure.text_width(&text, size, false) <= 84.0, "the painted text fits the 92 pt tile: {text}");
}

#[test]
fn source_linked_point_labels_use_each_points_cell_format() {
    let mut wb = Workbook::new();
    let whole = wb.styles.intern(Style { num_fmt: gridcraft_model::NumFmt(Arc::from("0")), ..Style::default() });
    let decimal = wb.styles.intern(Style { num_fmt: gridcraft_model::NumFmt(Arc::from("0.00")), ..Style::default() });
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "Data".into();
        for (row, (cat, style)) in [("A", whole), ("B", whole), ("C", decimal)].into_iter().enumerate() {
            let r = row as u32 + 1;
            s.set_value(CellRef::new(r, 0), Value::from(cat));
            s.set_value(CellRef::new(r, 1), Value::Number(12.0));
            s.set_style(CellRef::new(r, 1), style);
        }
    }
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = true;
    c.format.data_label_options = Some(ChartDataLabels { number_format_linked: true, ..Default::default() });
    c.series = vec![Series {
        name: None,
        categories: Some("Data!$A$2:$A$4".into()),
        values: "Data!$B$2:$B$4".into(),
        bubble_sizes: None,
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        number_format: None,
        innermost_categories: false,
    }];
    let data = resolve(&wb, 0, &c);
    assert_eq!(data.series[0].number_format, "0", "the series format stays the first cell's");
    assert_eq!(data.series[0].point_number_formats.len(), 3);
    assert!(
        std::sync::Arc::ptr_eq(&data.series[0].point_number_formats[0].0, &data.series[0].point_number_formats[1].0),
        "equal styles share one format allocation"
    );
    assert_eq!(data.series[0].source_number_format(2), "0.00");
    let prims = render(&c, &data, 480.0, 300.0, &ApproxMeasure);
    let labels: Vec<&str> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { role, text, .. } if role == "data_labels" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&"12.00"), "point 2 uses its own cell format: {labels:?}");
    assert!(labels.contains(&"12"), "point 1 uses the 0 format: {labels:?}");
}

#[test]
fn a_trimmed_reference_uses_the_evaluated_width_for_point_formats() {
    let mut wb = Workbook::new();
    let decimal = wb.styles.intern(Style { num_fmt: gridcraft_model::NumFmt(Arc::from("0.00")), ..Style::default() });
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "Data".into();
        for row in 0..3 {
            s.set_value(CellRef::new(row, 0), Value::Number(12.0));
            s.set_style(CellRef::new(row, 0), decimal);
        }
    }
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![Series {
        name: None,
        categories: None,
        values: "Data!$A:$B".into(),
        bubble_sizes: None,
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        number_format: None,
        innermost_categories: false,
    }];
    let data = resolve(&wb, 0, &c);
    assert_eq!(data.series[0].values.len(), 3);
    assert_eq!(data.series[0].source_number_format(1), "0.00", "the evaluated one-column width maps point 1 to A2");
}

#[test]
fn linear_ticks_keep_a_final_tick_for_tiny_steps() {
    let scale = Scale { min: 0.0, max: 1.0, step: 1e-20, logarithmic: false, reversed: false };
    let ticks = scale.ticks();
    assert!(ticks.len() <= 51);
    assert_eq!(ticks.last(), Some(&1.0), "the final tick reaches the axis end");
}
#[test]
fn logarithmic_ticks_fall_back_when_no_decade_is_inside() {
    let scale = Scale { min: 2.0, max: 5.0, step: 1.0, logarithmic: true, reversed: false };
    assert_eq!(scale.ticks(), vec![2.0, 5.0]);
}

#[test]
fn logarithmic_ticks_cover_the_whole_bounded_range() {
    let wide = Scale { min: 1.0, max: 1e100, step: 1.0, logarithmic: true, reversed: false };
    let ticks = wide.ticks();
    assert!(ticks.len() <= 51, "the tick cap holds: {}", ticks.len());
    assert_eq!(ticks.first(), Some(&1.0));
    assert_eq!(ticks.last(), Some(&1e100), "the upper bound keeps a tick");
    assert!(ticks.windows(2).all(|w| w[1] > w[0]));
    let sub = Scale { min: 1e-310, max: 1e-309, step: 1.0, logarithmic: true, reversed: false };
    let ticks = sub.ticks();
    assert_eq!(ticks.len(), 2);
    assert!(ticks.iter().all(|v| *v > 0.0), "subnormal decades stay positive: {ticks:?}");
}
#[test]
fn chart_trendline_labels_fit_using_effective_font_size() {
    let mut c = chart(ChartKind::ScatterLines);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let plot_color = [1, 2, 3, 255];
    c.format.plot_area.fill = Some(plot_color);
    c.format.text.insert("trendline".into(), gridcraft_model::ChartTextFormat { size: Some(32.0), ..Default::default() });
    let mut data = sample(c.kind);
    data.series[0]
        .trendlines
        .push(TrendlineData { spec: Trendline { display_equation: true, display_r_squared: true, ..Default::default() }, color: [3, 2, 1, 255] });
    for position in [None, Some([0.1, 0.5])] {
        c.format.trendline_label_position = position;
        let prims = render(&c, &data, 260.0, 220.0, &ApproxMeasure);
        let (px, py, pw, ph) = prims
            .iter()
            .find_map(|p| match p {
                Prim::Rect { x, y, w, h, fill: Some(fill), .. } if *fill == plot_color => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .expect("plot bounds");
        let labels: Vec<_> = prims.iter().filter(|p| matches!(p, Prim::Text { role, .. } if role == "trendline")).collect();
        assert_eq!(labels.len(), 2);
        assert!(labels.iter().any(|p| matches!(p, Prim::Text { text, .. } if text.ends_with('…'))));
        for p in labels {
            if let Prim::Text { x, y, text, size, bold, align, .. } = p {
                assert_eq!(*size, 32.0);
                assert_eq!(*align, HAlign::Right);
                let width = ApproxMeasure.text_width(text, *size, *bold);
                assert!(width <= pw - 8.0, "{p:?}");
                assert!(*x - width >= px - 0.01 && *x <= px + pw + 0.01, "{p:?}");
                assert!(*y >= py - 0.01 && *y + size <= py + ph + 0.01, "{p:?}");
            }
        }
    }
}

#[test]
fn chart_minor_ticks_and_custom_grid_strokes_are_bounded() {
    let mut c = chart(ChartKind::ScatterLines);
    let data = sample(ChartKind::ScatterLines);
    c.format.y_axis.minor_tick = Some("out".into());
    c.format.y_axis.minor_unit = Some(0.00000001);
    c.format.y_axis.tick_line.color = Some([255, 0, 128, 255]);
    c.format.y_axis.tick_line.width = Some(2.0);
    c.format.horizontal_gridline.color = Some([1, 2, 3, 255]);
    c.format.horizontal_gridline.width = Some(2.5);
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p,Prim::Line {color,width,..} if *color==[255,0,128,255] && *width==2.0)));
    assert!(prims.iter().any(|p| matches!(p,Prim::Line {color,width,..} if *color==[1,2,3,255] && *width==2.5)));
    assert!(prims.len() < 2000);
}

#[test]
fn chart_minor_ticks_exclude_major_ticks_relative_to_manual_minimum() {
    for (min, major_unit, minor_unit) in [(3.0, 5.0, 1.0), (-3.0, 5.0, 1.0), (0.5, 1.0, 0.2), (-0.5, 1.0, 0.2)] {
        let span = major_unit * 3.0;
        for reversed in [false, true] {
            let mut c = chart(ChartKind::ScatterLines);
            let plot_color = [1, 2, 3, 255];
            let x_color = [4, 5, 6, 255];
            let y_color = [7, 8, 9, 255];
            c.format.plot_area.fill = Some(plot_color);
            for (axis, color) in [(&mut c.format.x_axis, x_color), (&mut c.format.y_axis, y_color)] {
                axis.minimum = Some(min);
                axis.maximum = Some(min + span);
                axis.major_unit = Some(major_unit);
                axis.minor_unit = Some(minor_unit);
                axis.minor_tick = Some("out".into());
                axis.tick_line.color = Some(color);
                axis.reversed = reversed;
            }
            let prims = render(&c, &sample(c.kind), 640.0, 400.0, &ApproxMeasure);
            let (px, py, pw, ph) = prims
                .iter()
                .find_map(|p| match p {
                    Prim::Rect { x, y, w, h, fill: Some(fill), .. } if *fill == plot_color => Some((*x, *y, *w, *h)),
                    _ => None,
                })
                .expect("plot bounds");
            let expected: Vec<_> = (1..15).filter(|i| i % 5 != 0).map(|i| min + i as f64 * minor_unit).collect();
            for (horizontal, color) in [(true, x_color), (false, y_color)] {
                let mut values: Vec<_> = prims
                    .iter()
                    .filter_map(|p| match p {
                        Prim::Line { pts, color: actual, .. } if *actual == color => {
                            let p = pts.first().expect("tick start");
                            let f = if horizontal { (p[0] - px) / pw } else { (py + ph - p[1]) / ph };
                            Some(min + f64::from(if reversed { 1.0 - f } else { f }) * span)
                        }
                        _ => None,
                    })
                    .collect();
                values.sort_by(f64::total_cmp);
                assert_eq!(values.len(), expected.len(), "{min} {reversed} {horizontal}: {values:?}");
                for (actual, expected) in values.iter().zip(&expected) {
                    assert!((actual - expected).abs() < 1e-4, "{min} {reversed} {horizontal}: {values:?}");
                }
            }
        }
    }
}

#[test]
fn primary_tick_marks_add_short_axis_lines_in_both_orientations() {
    for kind in [ChartKind::ColumnClustered, ChartKind::BarClustered, ChartKind::ScatterLines] {
        let mut c = chart(kind);
        let data = sample(kind);
        let before = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
        c.format.x_axis.major_tick = Some("cross".into());
        c.format.y_axis.major_tick = Some("out".into());
        let after = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
        assert!(after.len() > before.len(), "{kind:?}");
        let texts =
            |prims: Vec<Prim>| prims.into_iter().filter_map(|p| if let Prim::Text { text, .. } = p { Some(text) } else { None }).collect::<Vec<_>>();
        assert_eq!(texts(before), texts(after));
        c.format.x_axis.major_tick = Some("none".into());
        c.format.y_axis.major_tick = Some("none".into());
        assert_eq!(render(&c, &data, 640.0, 400.0, &ApproxMeasure).len(), render(&chart(kind), &data, 640.0, 400.0, &ApproxMeasure).len());
    }
}

#[test]
fn scatter_series_format_changes_real_geometry_and_can_hide_lines() {
    let mut c = chart(ChartKind::ScatterLines);
    let data = sample(ChartKind::ScatterLines);
    let color = data.series[0].color;
    c.format
        .series
        .insert(0, gridcraft_model::ChartSeriesFormat { marker: Some("square".into()), line_width: Some(4.0), dashed: true, ..Default::default() });
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p,Prim::Polygon {pts,fill,..} if pts.len()==4 && *fill==color)));
    assert!(prims.iter().any(|p| matches!(p,Prim::Line {color:c,width,dash,..} if *c==color && *width==4.0 && *dash)));
    c.format.series.get_mut(&0).unwrap().no_line = true;
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(!prims.iter().any(|p| matches!(p,Prim::Line {color:c,dash:true,..} if *c==color)));
}

#[test]
fn bar_series_border_uses_configured_line_color() {
    let mut c = chart(ChartKind::ColumnClustered);
    let data = sample(ChartKind::ColumnClustered);
    let expected = [12, 34, 56, 255];
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { border_width: Some(2.0), line_color: Some(expected), ..Default::default() });
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Rect { stroke: Some((color, width)), .. } if *color == expected && *width == 2.0)));
}

#[test]
fn bar_point_formats_override_fill_and_border() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    let mut data = sample(ChartKind::ColumnClustered);
    data.series.truncate(1);
    let series_color = data.series[0].color;
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            points: std::collections::BTreeMap::from([
                (1u16, gridcraft_model::ChartPointFormat { fill_color: Some(red), ..Default::default() }),
                (2u16, gridcraft_model::ChartPointFormat { line_color: Some(blue), line_width: Some(2.0), ..Default::default() }),
            ]),
            ..Default::default()
        },
    );
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let bars: Vec<(Rgba, Option<(Rgba, f32)>)> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { fill: Some(fill), stroke, w, h, .. } if *w > 1.0 && *h > 1.0 => Some((*fill, *stroke)),
            _ => None,
        })
        .collect();
    assert_eq!(bars.iter().filter(|(fill, _)| *fill == red).count(), 1, "point 1's fill wins");
    assert!(bars.iter().any(|(_, stroke)| *stroke == Some((blue, 2.0))), "point 2's border wins");
    assert!(bars.iter().any(|(fill, _)| *fill == series_color), "other bars keep the series colour");
}

#[test]
fn line_point_format_overrides_its_marker() {
    let mut c = chart(ChartKind::Line);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    let mut data = sample(ChartKind::Line);
    data.series.truncate(1);
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            points: std::collections::BTreeMap::from([(
                0u16,
                gridcraft_model::ChartPointFormat { marker: Some("square".into()), marker_size: Some(9.0), ..Default::default() },
            )]),
            ..Default::default()
        },
    );
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let squares: Vec<&Vec<[f32; 2]>> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Polygon { pts, .. } if pts.len() == 4 => Some(pts),
            _ => None,
        })
        .collect();
    assert_eq!(squares.len(), 1, "only the point with a marker override adds a marker");
    let square = squares[0];
    let width = square.iter().map(|p| p[0]).fold(f32::MIN, f32::max) - square.iter().map(|p| p[0]).fold(f32::MAX, f32::min);
    assert!((width - 9.0).abs() < 1e-3, "marker_size is the marker's diameter: {width}");
}

#[test]
fn radar_point_format_draws_its_marker() {
    let mut c = chart(ChartKind::Radar);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    let mut data = sample(ChartKind::Radar);
    data.series.truncate(1);
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            points: std::collections::BTreeMap::from([(
                1u16,
                gridcraft_model::ChartPointFormat { marker: Some("diamond".into()), marker_size: Some(8.0), ..Default::default() },
            )]),
            ..Default::default()
        },
    );
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Polygon { pts, .. } if pts.len() == 4)), "the radar point's diamond marker is drawn");
}

#[test]
fn empty_point_format_map_does_not_change_rendering() {
    for kind in [
        ChartKind::ColumnClustered,
        ChartKind::BarStacked,
        ChartKind::LineMarkers,
        ChartKind::ScatterLines,
        ChartKind::Pie,
        ChartKind::Doughnut,
        ChartKind::Radar,
    ] {
        let data = sample(kind);
        let plain = render(&chart(kind), &data, 640.0, 400.0, &ApproxMeasure);
        let mut empty = chart(kind);
        empty.format.series.insert(0, gridcraft_model::ChartSeriesFormat { points: std::collections::BTreeMap::new(), ..Default::default() });
        assert_eq!(plain, render(&empty, &data, 640.0, 400.0, &ApproxMeasure), "{kind:?}");

        // An empty map also leaves the series' existing format untouched.
        let mut styled = chart(kind);
        styled.format.series.insert(0, gridcraft_model::ChartSeriesFormat { border_width: Some(2.0), ..Default::default() });
        let mut styled_empty = chart(kind);
        styled_empty.format.series.insert(
            0,
            gridcraft_model::ChartSeriesFormat { border_width: Some(2.0), points: std::collections::BTreeMap::new(), ..Default::default() },
        );
        assert_eq!(
            render(&styled, &data, 640.0, 400.0, &ApproxMeasure),
            render(&styled_empty, &data, 640.0, 400.0, &ApproxMeasure),
            "{kind:?} with a series border"
        );
    }
}

#[test]
fn hollow_markers_have_independent_contours_and_number_formats_are_axis_only() {
    let mut c = chart(ChartKind::ScatterLines);
    c.format.y_axis.number_format = Some("0.0 \"kg\"".into());
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            marker_no_fill: true,
            marker_border_color: Some([220, 0, 0, 255]),
            marker_border_width: Some(2.0),
            line_color: Some([10, 20, 30, 128]),
            ..Default::default()
        },
    );
    let mut data = sample(ChartKind::ScatterLines);
    data.series[0].number_format = "0.0".into();
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p,Prim::Circle {fill:None,stroke:Some((color,w)),..} if *color==[220,0,0,255] && *w==2.0)));
    assert!(prims.iter().any(|p| matches!(p,Prim::Line {color,..} if *color==[10,20,30,128])));
    assert!(prims.iter().any(|p| matches!(p,Prim::Text {text,..} if text.ends_with("kg"))));
    assert!(prims.iter().any(|p| matches!(p,Prim::Text {text,..} if text=="12000.0")));
}

#[test]
fn gap_width_changes_column_geometry_and_new_markers_stay_finite() {
    let mut c = chart(ChartKind::ColumnClustered);
    let data = sample(ChartKind::ColumnClustered);
    let width = |prims: Vec<Prim>| {
        prims
            .into_iter()
            .find_map(|p| match p {
                Prim::Rect { w, h, fill: Some(color), .. } if color == data.series[0].color && h > 20.0 => Some(w),
                _ => None,
            })
            .unwrap()
    };
    c.format.gap_width = Some(0.0);
    let wide = width(render(&c, &data, 640.0, 400.0, &ApproxMeasure));
    c.format.gap_width = Some(500.0);
    let narrow = width(render(&c, &data, 640.0, 400.0, &ApproxMeasure));
    assert!(wide > narrow);
    c.kind = ChartKind::Scatter;
    for marker in ["star", "plus", "dash"] {
        c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { marker: Some(marker.into()), marker_size: Some(72.0), ..Default::default() });
        let prims = render(&c, &sample(ChartKind::Scatter), 640.0, 400.0, &ApproxMeasure);
        assert_sane(&prims, 640.0, 400.0);
    }
}

fn series(name: &str, values: &[f64], color: Rgba, kind: ChartKind) -> SeriesData {
    SeriesData {
        name: name.into(),
        values: values.iter().map(|v| Some(*v)).collect(),
        x: Some(values.iter().enumerate().map(|(i, _)| Some(i as f64 * 1.5 + 2.0)).collect()),
        sizes: Some(values.iter().map(|v| Some(v.abs() + 1.0)).collect()),
        color,
        kind,
        secondary: false,
        smooth: false,
        trendlines: Vec::new(),
        number_format: "$#,##0".into(),
        point_number_formats: Vec::new(),
    }
}

fn sample(kind: ChartKind) -> ChartData {
    let cats = ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6"];
    let k2 = if kind == ChartKind::Combo { ChartKind::Line } else { kind };
    let k1 = if kind == ChartKind::Combo { ChartKind::ColumnClustered } else { kind };
    let mut b = series("East", &[38000.0, 30000.0, 45000.0, 61870.0, 52000.0, 41000.0], [200, 80, 40, 255], k2);
    b.secondary = kind == ChartKind::Combo;
    ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: cats.iter().map(ToString::to_string).collect(),
        series: vec![
            series("North", &[12000.0, -4000.0, 23000.0, 31000.0, 18000.0, 27000.0], [20, 96, 130, 255], k1),
            b,
            series("South", &[9000.0, 11000.0, 8000.0, 15000.0, 21000.0, 17000.0], [25, 107, 36, 255], k2),
        ],
    }
}

fn coords(p: &Prim) -> Vec<f32> {
    match p {
        Prim::Rect { x, y, w, h, .. } => vec![*x, *y, x + w, y + h],
        Prim::Line { pts, width, .. } => pts.iter().flat_map(|p| [p[0], p[1]]).chain([*width]).collect(),
        Prim::Polygon { pts, .. } => pts.iter().flat_map(|p| [p[0], p[1]]).collect(),
        Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, .. } => vec![*cx, *cy, *r_outer, *r_inner, *a0, *a1],
        Prim::Circle { cx, cy, r, .. } => vec![*cx, *cy, *r],
        Prim::Image { x, y, w, h, .. } => vec![*x, *y, x + w, y + h],
        Prim::Text { x, y, size, rotation, .. } => vec![*x, *y, *size, *rotation],
    }
}

fn assert_sane(prims: &[Prim], w: f32, h: f32) {
    let eps = 0.01;
    for p in prims {
        assert!(coords(p).iter().all(|v| v.is_finite()), "non-finite: {p:?}");
        let inside = |x: f32, y: f32| x >= -eps && x <= w + eps && y >= -eps && y <= h + eps;
        match p {
            Prim::Rect { x, y, w: rw, h: rh, .. } | Prim::Image { x, y, w: rw, h: rh, .. } => {
                assert!(inside(*x, *y) && inside(x + rw, y + rh), "{p:?}");
            }
            Prim::Line { pts, .. } | Prim::Polygon { pts, .. } => assert!(pts.iter().all(|q| inside(q[0], q[1])), "{p:?}"),
            Prim::Wedge { cx, cy, r_outer, .. } => assert!(inside(cx - r_outer, cy - r_outer) && inside(cx + r_outer, cy + r_outer), "{p:?}"),
            Prim::Circle { cx, cy, r, .. } => assert!(inside(cx - r, cy - r) && inside(cx + r, cy + r), "{p:?}"),
            Prim::Text { x, y, .. } => assert!(inside(*x, *y), "{p:?}"),
        }
    }
}

fn texts(prims: &[Prim]) -> Vec<&str> {
    prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn every_kind_renders_sanely() {
    let m = ApproxMeasure;
    for kind in ALL_KINDS {
        for legend in [LegendPos::Bottom, LegendPos::Top, LegendPos::Left, LegendPos::Right] {
            let mut c = chart(kind);
            c.legend = legend;
            let d = sample(kind);
            let (w, h) = (640.0, 400.0);
            let prims = render(&c, &d, w, h, &m);
            assert!(prims.len() > 3, "{kind:?}: too few prims");
            assert_sane(&prims, w, h);
            let t = texts(&prims);
            assert!(t.contains(&"Quarterly Sales"), "{kind:?}: no title");
            let entries = legend_entries(&c, &d);
            for (name, _, _) in &entries {
                assert!(t.contains(&name.as_str()), "{kind:?} {legend:?}: legend entry {name} missing");
            }
            let n_shapes = prims.iter().filter(|p| !matches!(p, Prim::Text { .. })).count();
            assert!(n_shapes > 2, "{kind:?}: nothing drawn");
        }
    }
}

#[test]
fn pareto_sorts_categories_and_draws_the_cumulative_line() {
    let mut c = chart(ChartKind::Pareto);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    // A appears twice: Excel groups equal categories and sums them (A = 15).
    let cats = ["A", "B", "A", "C"];
    let vals = [10.0, 40.0, 5.0, 20.0];
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: cats.iter().map(|s| s.to_string()).collect(),
        series: vec![series("Count", &vals, [20, 96, 130, 255], ChartKind::Pareto)],
    };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let x_of = |label: &str| {
        prims.iter().find_map(|p| match p {
            Prim::Text { x, text, .. } if text == label => Some(*x),
            _ => None,
        })
    };
    let (a, b, cc) = (x_of("A").unwrap(), x_of("B").unwrap(), x_of("C").unwrap());
    assert!(b < cc && cc < a, "grouped and sorted largest first: B C A");
    // Three cumulative markers and the line itself.
    assert_eq!(prims.iter().filter(|p| matches!(p, Prim::Circle { r, .. } if *r == 2.0)).count(), 3);
    assert!(prims.iter().any(|p| matches!(p, Prim::Line { pts, .. } if pts.len() == 3)), "cumulative line");
    let t = texts(&prims);
    assert!(t.contains(&"100%"), "right percentage axis labels: {t:?}");
}

/// The frame reverses category labels; the bars and cumulative line must follow those labels.
#[test]
fn a_reversed_pareto_category_axis_moves_bars_and_labels_together() {
    let mut c = chart(ChartKind::Pareto);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    let color: Rgba = [20, 96, 130, 255];
    let d = ChartData {
        categories: ["A", "B"].map(String::from).to_vec(),
        series: vec![series("Count", &[10.0, 1.0], color, ChartKind::Pareto)],
        ..Default::default()
    };
    let label_x = |prims: &[Prim], text: &str| {
        prims.iter().find_map(|p| match p {
            Prim::Text { x, text: t, .. } if t == text => Some(*x),
            _ => None,
        })
    };
    let bars = |prims: &[Prim]| {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { x, w, h, fill: Some(f), .. } if *f == color => Some((*x + *w / 2.0, *h)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let normal = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let (a, b) = (label_x(&normal, "A").unwrap(), label_x(&normal, "B").unwrap());
    assert!(a < b, "the unreversed Pareto sorts largest first");
    let tall = bars(&normal).into_iter().max_by(|l, r| l.1.total_cmp(&r.1)).unwrap().0;
    assert!((tall - a).abs() < 2.0, "the tall bar sits below the first category");

    c.format.x_axis.reversed = true;
    let reversed = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let (a, b) = (label_x(&reversed, "A").unwrap(), label_x(&reversed, "B").unwrap());
    assert!(b < a, "the reversed axis reverses the labels");
    let tall = bars(&reversed).into_iter().max_by(|l, r| l.1.total_cmp(&r.1)).unwrap().0;
    assert!((tall - a).abs() < 2.0, "the tall bar follows its reversed label, not its old slot");
    let first_cumulative = reversed
        .iter()
        .find_map(|p| match p {
            Prim::Line { pts, .. } if pts.len() == 2 && (pts[0][0] - tall).abs() < 2.0 => Some(pts[0][0]),
            _ => None,
        })
        .expect("two-point cumulative line under the tall bar");
    assert!((first_cumulative - tall).abs() < 0.001, "the cumulative line follows the same slot");
}

#[test]
fn pareto_secondary_axis_is_fixed_at_100_percent() {
    let mut c = chart(ChartKind::Pareto);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    let cats = ["A", "B", "C", "D", "E"];
    let vals = [50.0, 20.0, 10.0, 5.0, 15.0];
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: cats.iter().map(|s| s.to_string()).collect(),
        series: vec![series("Count", &vals, [20, 96, 130, 255], ChartKind::Pareto)],
    };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    // The secondary axis runs 0–100%, so the cumulative line can use the plot's full height.
    let mut ticks: Vec<(f32, &str)> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { y, text, .. } if text.ends_with('%') => Some((*y, text.as_str())),
            _ => None,
        })
        .collect();
    ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let labels: Vec<&str> = ticks.iter().map(|(_, t)| *t).collect();
    // Top of the plot first: 100% down to 0%, with no 120% headroom.
    assert_eq!(labels, ["100%", "80%", "60%", "40%", "20%", "0%"], "fixed 0–100% axis with a 20% step");
    // Evenly spaced: 0.2 of the scale per step.
    let first = ticks.first().map(|(y, _)| *y).unwrap_or_default();
    let last = ticks.last().map(|(y, _)| *y).unwrap_or_default();
    let step = (last - first) / 5.0;
    for (i, (y, label)) in ticks.iter().enumerate() {
        assert!((first + step * i as f32 - y).abs() < 0.5, "{label} sits on its 0.2 step: {ticks:?}");
    }
    // The cumulative line's last point (100%) lands on the 100% tick, and A's 50% midway.
    let line = prims
        .iter()
        .find_map(|p| match p {
            Prim::Line { pts, .. } if pts.len() == 5 => Some(pts.clone()),
            _ => None,
        })
        .expect("cumulative line");
    let top = first;
    let mid = (first + last) / 2.0;
    assert!((line[4][1] - top).abs() < 0.01, "line top {} on the 100% tick {top}", line[4][1]);
    assert!((line[0][1] - mid).abs() < 0.01, "A's 50% {} halfway up the axis ({mid})", line[0][1]);
}

#[test]
fn pareto_bins_numbers_when_there_is_no_category_range() {
    let mut c = chart(ChartKind::Pareto);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    c.series.push(Series { name: Some("Values".into()), values: "Data!$A$1:$A$6".into(), ..Default::default() });
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec![],
        series: vec![series("Values", &[1.0, 1.0, 1.0, 2.0, 2.0, 3.0], [20, 96, 130, 255], ChartKind::Pareto)],
    };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert_eq!(prims.iter().filter(|p| matches!(p, Prim::Circle { r, .. } if *r == 2.0)).count(), 3, "three bins");
    assert!(prims.iter().any(|p| matches!(p, Prim::Line { pts, .. } if pts.len() == 3)), "cumulative line");
    let t = texts(&prims);
    assert!(t.iter().any(|s| s.starts_with('[') && s.contains(", ")), "bin labels: {t:?}");
}

#[test]
fn pareto_skips_cumulative_line_for_signed_categories() {
    let mut c = chart(ChartKind::Pareto);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec!["A".into(), "B".into()],
        series: vec![series("Count", &[10.0, -5.0], [20, 96, 130, 255], ChartKind::Pareto)],
    };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    // A negative category makes the cumulative percentage meaningless, so no line or markers.
    // The cumulative line is the only 1.5 px polyline a Pareto draws (bars are rects, axes 0.75).
    let line = |prims: &[Prim]| prims.iter().any(|p| matches!(p, Prim::Line { pts, width, .. } if *width == 1.5 && pts.len() >= 2));
    assert_eq!(prims.iter().filter(|p| matches!(p, Prim::Circle { r, .. } if *r == 2.0)).count(), 0);
    assert!(!line(&prims), "signed categories draw no cumulative line");
    // The same chart with nonnegative values does draw it, so the check above can fail.
    let d = ChartData { series: vec![series("Count", &[10.0, 5.0], [20, 96, 130, 255], ChartKind::Pareto)], ..d };
    assert!(line(&render(&c, &d, 640.0, 400.0, &ApproxMeasure)), "nonnegative categories draw the cumulative line");
}

#[test]
fn pareto_caps_cumulative_line_and_markers() {
    let mut c = chart(ChartKind::Pareto);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    let n = MAX_MARKERS + 1000;
    let cats: Vec<String> = (0..n).map(|i| format!("C{i}")).collect();
    let vals: Vec<f64> = (0..n).map(|i| (i % 7 + 1) as f64).collect();
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: cats,
        series: vec![series("Count", &vals, [20, 96, 130, 255], ChartKind::Pareto)],
    };
    // Wide enough for markers: they stop at MAX_MARKERS.
    let wide = render(&c, &d, 30_000.0, 400.0, &ApproxMeasure);
    assert_eq!(wide.iter().filter(|p| matches!(p, Prim::Circle { r, .. } if *r == 2.0)).count(), MAX_MARKERS);
    // Narrow columns carry no marker information; the line is decimated instead.
    let narrow = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert_eq!(narrow.iter().filter(|p| matches!(p, Prim::Circle { r, .. } if *r == 2.0)).count(), 0);
    let longest = narrow.iter().filter_map(|p| match p {
        Prim::Line { pts, .. } if pts.len() > 2 => Some(pts.len()),
        _ => None,
    });
    assert!(longest.max().unwrap_or(0) < n, "the cumulative line is decimated");
}

#[test]
fn pareto_legend_uses_the_supplied_label() {
    let mut c = chart(ChartKind::Pareto);
    c.legend = LegendPos::Bottom;
    let d = sample(ChartKind::Pareto);
    let entries = legend_entries_with(&c, &d, &ChartLabels { cumulative: "Kumuliert %" });
    assert!(entries.iter().any(|(name, _, sw)| name == "Kumuliert %" && *sw == Swatch::Line), "{entries:?}");
}

#[test]
fn pareto_line_falls_back_to_the_second_theme_accent() {
    let c = chart(ChartKind::Pareto);
    // A resolved short palette (one series) has no second colour: the line must still stand
    // apart from the bars instead of reusing the first series colour.
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect(),
        series: vec![series("Count", &[4.0, 3.0, 2.0, 1.0], [20, 96, 130, 255], ChartKind::Pareto)],
    };
    let accent = series_color(&gridcraft_model::Theme::default(), 1);
    assert_ne!(accent, d.series[0].color);
    let entries = legend_entries(&c, &d);
    assert_eq!(entries.get(1).map(|e| e.1), Some(accent), "the legend swatch matches the line");
    let lines: Vec<Rgba> = render(&c, &d, 640.0, 400.0, &ApproxMeasure)
        .iter()
        .filter_map(|p| match p {
            Prim::Line { color, width, .. } if *width == 1.5 => Some(*color),
            _ => None,
        })
        .collect();
    assert!(lines.contains(&accent), "{lines:?}");
    // A second palette colour still takes precedence.
    let d = ChartData { palette: vec![[1, 2, 3, 255], [9, 8, 7, 255]], ..d };
    assert_eq!(legend_entries(&c, &d).get(1).map(|e| e.1), Some([9, 8, 7, 255]));
}

#[test]
fn doughnut_draws_each_series_as_a_ring() {
    let mut c = chart(ChartKind::Doughnut);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.hole_size = 25;
    c.first_slice_angle = 0;
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B", "C"].iter().map(|s| s.to_string()).collect(),
        series: vec![
            series("Inner", &[1.0, 2.0, 3.0], [20, 96, 130, 255], ChartKind::Doughnut),
            series("Middle", &[3.0, 2.0, 1.0], [221, 132, 82, 255], ChartKind::Doughnut),
            series("Outer", &[1.0, 1.0, 1.0], [89, 161, 79, 255], ChartKind::Doughnut),
        ],
    };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let wedges: Vec<(f32, f32, f32)> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { r_outer, r_inner, a0, .. } => Some((*r_outer, *r_inner, *a0)),
            _ => None,
        })
        .collect();
    assert_eq!(wedges.len(), 9, "three rings of three slices");
    // Excel draws the first series as the innermost ring; the hole is 25% of the radius.
    assert!(wedges[0].0 < wedges[3].0 && wedges[3].0 < wedges[6].0, "{wedges:?}");
    assert!(wedges[0].1 > 0.0, "hole: {wedges:?}");
}

#[test]
fn doughnut_with_many_series_still_draws_the_outer_rings() {
    let mut c = chart(ChartKind::Doughnut);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.hole_size = 75;
    // The annulus is a few dozen pixels tall and there are far more series than pixels, so every
    // ring is thinner than 1 px. The chart used to draw nothing at all.
    let many = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B"].iter().map(|s| s.to_string()).collect(),
        series: (0..255).map(|i| series(&format!("S{i}"), &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Doughnut)).collect(),
    };
    let single = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B"].iter().map(|s| s.to_string()).collect(),
        // Two series, so the title fallback (a lone series names the chart) does not shrink the plot.
        series: vec![
            series("Only", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Doughnut),
            series("Other", &[1.0, 1.0], [221, 132, 82, 255], ChartKind::Doughnut),
        ],
    };
    let (w, h) = (640.0, 400.0);
    let radii = |d: &ChartData| -> Vec<f32> {
        render(&c, d, w, h, &ApproxMeasure)
            .iter()
            .filter_map(|p| match p {
                Prim::Wedge { r_outer, .. } => Some(*r_outer),
                _ => None,
            })
            .collect()
    };
    let outer = radii(&many);
    assert!(!outer.is_empty(), "a sub-pixel ring must not suppress the whole chart");
    let mut distinct = outer.clone();
    distinct.sort_by(f32::total_cmp);
    distinct.dedup();
    assert!(distinct.len() > 8, "only {} rings drawn", distinct.len());
    assert!(distinct.len() < 255, "too many rings for the pixels available: {}", distinct.len());
    // The outermost ring still reaches the plot radius the single-ring chart uses.
    let r = radii(&single).into_iter().fold(0.0f32, f32::max);
    let drawn = distinct.last().copied().unwrap_or(0.0);
    assert!((drawn - r).abs() < 0.01, "outermost ring {drawn} of {r}");
}

#[test]
fn doughnut_one_pixel_rings_skip_the_separator_stroke() {
    let mut c = chart(ChartKind::Doughnut);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.hole_size = 75;
    // 255 series over a 46-pixel annulus: every drawn ring is one pixel tall, narrower than the
    // 1.5-pixel white separator, which would otherwise paint over both neighbouring rings.
    let thin = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B"].iter().map(|s| s.to_string()).collect(),
        series: (0..255).map(|i| series(&format!("S{i}"), &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Doughnut)).collect(),
    };
    let strokes: Vec<Option<(Rgba, f32)>> = render(&c, &thin, 640.0, 400.0, &ApproxMeasure)
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { stroke, .. } => Some(*stroke),
            _ => None,
        })
        .collect();
    assert!(!strokes.is_empty(), "the chart must still draw its rings");
    assert!(strokes.iter().all(Option::is_none), "a 1.5px stroke covers a 1px band: {strokes:?}");

    // A ring with room for the separator keeps it.
    let thick = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B"].iter().map(|s| s.to_string()).collect(),
        series: vec![
            series("Inner", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Doughnut),
            series("Outer", &[1.0, 1.0], [221, 132, 82, 255], ChartKind::Doughnut),
        ],
    };
    let strokes: Vec<Option<(Rgba, f32)>> = render(&c, &thick, 640.0, 400.0, &ApproxMeasure)
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { stroke, .. } => Some(*stroke),
            _ => None,
        })
        .collect();
    assert!(!strokes.is_empty());
    assert!(strokes.iter().all(Option::is_some), "wide rings keep their separators: {strokes:?}");
}

#[test]
fn doughnut_wedge_budget_bounds_many_series_and_categories() {
    let mut c = chart(ChartKind::Doughnut);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.hole_size = 75;
    c.first_slice_angle = 0;
    // 20,000 categories across 80 series would be hundreds of thousands of wedges: the per-series
    // limit does not bound the product. The first ten categories of every ring are the largest.
    let cats = 20_000usize;
    let values: Vec<f64> = (0..cats).map(|j| if j < 10 { 1000.0 } else { 1.0 }).collect();
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: (0..cats).map(|j| format!("C{j}")).collect(),
        series: (0..80)
            .map(|i| SeriesData { name: format!("S{i}"), values: values.iter().map(|v| Some(*v)).collect(), ..SeriesData::default() })
            .collect(),
    };
    let wedges: Vec<(f32, f32)> = render(&c, &d, 640.0, 400.0, &ApproxMeasure)
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { r_outer, a0, a1, .. } => Some((*r_outer, *a1 - *a0)),
            _ => None,
        })
        .collect();
    assert!(!wedges.is_empty(), "the innermost ring must still be drawn");
    let mut radii: Vec<f32> = wedges.iter().map(|(r, _)| *r).collect();
    radii.sort_by(f32::total_cmp);
    radii.dedup();
    assert!(radii.len() > 1, "every drawable ring is capped, not dropped");
    // A slice crossing 12 o'clock is split into two primitives, so each ring may add one.
    let budget = crate::render::MAX_WEDGES + radii.len();
    assert!(wedges.len() <= budget, "{} wedges for {} rings", wedges.len(), radii.len());

    // The first (innermost) ring keeps its largest slices and still fills the circle.
    let inner: Vec<f32> = wedges.iter().filter(|(r, _)| *r == radii[0]).map(|(_, a)| *a).collect();
    assert!(inner.len() < cats, "the ring was not capped: {}", inner.len());
    assert_eq!(inner.iter().filter(|a| **a > 0.1).count(), 10, "largest slices went missing");
    let cover: f32 = inner.iter().sum();
    assert!((cover - std::f32::consts::TAU).abs() < 0.01, "first ring covers {cover}");
}

#[test]
fn doughnut_first_slice_angle_rotates_the_start() {
    let mut c = chart(ChartKind::Doughnut);
    c.title = None;
    c.legend = LegendPos::None;
    c.first_slice_angle = 90;
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["A", "B"].iter().map(|s| s.to_string()).collect(),
        series: vec![series("Only", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Doughnut)],
    };
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let first = prims.iter().find_map(|p| match p {
        Prim::Wedge { a0, .. } => Some(*a0),
        _ => None,
    });
    assert!(first.is_some_and(|a| (a - std::f32::consts::FRAC_PI_2).abs() < 0.01), "{first:?}");
}

/// Every slice must occupy exactly its angular share, even when the first slice angle pushes the
/// start past 12 o'clock (the split at TAU used to put whole slices over their neighbours).
#[test]
fn rotated_wedges_cover_each_slice_once_without_overlap() {
    const TAU: f32 = std::f32::consts::TAU;
    for kind in [ChartKind::Doughnut, ChartKind::Pie] {
        for angle in [180u16, 270] {
            let mut c = chart(kind);
            c.title = None;
            c.legend = LegendPos::None;
            c.data_labels = false;
            c.first_slice_angle = angle;
            let d = ChartData {
                category_levels: vec![],
                palette: vec![[230, 126, 34, 255], [39, 174, 96, 255], [142, 68, 173, 255]],
                categories: ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect(),
                series: vec![series("Only", &[1.0; 4], [20, 96, 130, 255], kind)],
            };
            let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
            let wedges: Vec<(f32, f32)> = prims
                .iter()
                .filter_map(|p| match p {
                    Prim::Wedge { a0, a1, .. } => Some((*a0, *a1)),
                    _ => None,
                })
                .collect();
            assert!(wedges.len() >= 4, "{kind:?} at {angle}: {wedges:?}");
            for (a0, a1) in &wedges {
                assert!((0.0..TAU).contains(a0), "{kind:?} at {angle}: start {a0} outside [0, TAU)");
                assert!(*a1 > *a0 && *a1 <= TAU + 1e-4, "{kind:?} at {angle}: bad sweep {a0}..{a1}");
            }
            // Sample away from the boundaries: a correct four-slice chart covers every angle once.
            let steps = 1440;
            for k in 0..steps {
                let theta = (k as f32 + 0.5) * TAU / steps as f32;
                let cover = wedges.iter().filter(|(a0, a1)| theta >= *a0 && theta < *a1).count();
                assert_eq!(cover, 1, "{kind:?} at {angle}: {theta} covered {cover} times by {wedges:?}");
            }
        }
    }
}

/// A slice that crosses 12 o'clock is filled as two halves but outlined once: stroking each half
/// separately ran the white separator along the shared radial edge, straight through the slice.
#[test]
fn slice_crossing_twelve_has_no_internal_seam() {
    const TAU: f32 = std::f32::consts::TAU;
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.first_slice_angle = 90;
    let a = [230, 126, 34, 255];
    let b = [39, 174, 96, 255];
    let d = ChartData {
        category_levels: vec![],
        palette: vec![a, b],
        categories: ["A", "B"].iter().map(|s| s.to_string()).collect(),
        series: vec![series("Only", &[1.0, 1.0], a, ChartKind::Pie)],
    };
    let (w, h) = (400u32, 400u32);
    let prims = render(&c, &d, w as f32, h as f32, &ApproxMeasure);
    // The second slice starts at 270° and wraps past 0°, so it is drawn as two unstroked halves.
    let mut halves = 0;
    let mut cx = 0.0;
    let mut cy = 0.0;
    let mut r = 0.0;
    for p in &prims {
        if let Prim::Wedge { cx: x, cy: y, r_outer, a0, a1, fill, stroke, .. } = p
            && *fill == b
        {
            assert!(stroke.is_none(), "a split half must not stroke its shared edge: {p:?}");
            assert!(*a0 == 0.0 || *a1 == TAU, "the crossing slice is split at 12 o'clock: {p:?}");
            halves += 1;
            (cx, cy, r) = (*x, *y, *r_outer);
        }
    }
    assert_eq!(halves, 2, "one slice crosses 12 o'clock");
    // Exactly one outline covers the whole crossing slice, drawn as line primitives.
    assert_eq!(prims.iter().filter(|p| matches!(p, Prim::Line { color, .. } if *color == [255, 255, 255, 255])).count(), 1, "{prims:?}");
    // No white pixel inside the slice along 12 o'clock, where the shared edge used to be stroked.
    let img = rasterize(&prims, w, h, [255, 255, 255, 255]);
    for t in [0.3f32, 0.5, 0.7] {
        assert_eq!(pixel(&img, w, cx as u32, (cy - r * t) as u32), b, "white seam at {t} of the slice");
    }
}

#[test]
fn doughnut_legend_names_categories_and_matches_every_ring() {
    let mut c = chart(ChartKind::Doughnut);
    c.title = None;
    c.data_labels = false;
    c.legend = LegendPos::Right;
    c.first_slice_angle = 180;
    let d = ChartData {
        category_levels: vec![],
        palette: vec![[230, 126, 34, 255], [39, 174, 96, 255], [142, 68, 173, 255]],
        categories: ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect(),
        series: vec![
            series("Outer", &[1.0; 4], [20, 96, 130, 255], ChartKind::Doughnut),
            series("Inner", &[1.0; 4], [221, 132, 82, 255], ChartKind::Doughnut),
        ],
    };
    let entries = legend_entries(&c, &d);
    assert_eq!(entries.iter().map(|(name, _, _)| name.as_str()).collect::<Vec<_>>(), ["A", "B", "C", "D"]);

    let start = f32::from(c.first_slice_angle) * std::f32::consts::TAU / 360.0;
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let mut rings = Vec::new();
    for p in &prims {
        let Prim::Wedge { r_outer, a0, a1, fill, .. } = p else { continue };
        rings.push(*r_outer);
        let rel = ((a0 + a1) / 2.0 - start).rem_euclid(std::f32::consts::TAU);
        let cat = ((rel / (std::f32::consts::TAU / 4.0)) as usize).min(3);
        assert_eq!(*fill, entries[cat].1, "ring wedge at {a0}..{a1} does not match legend entry {}", entries[cat].0);
    }
    rings.sort_by(f32::total_cmp);
    rings.dedup();
    assert_eq!(rings.len(), 2, "two series must draw two rings");
}

#[test]
fn legend_counts() {
    let d = sample(ChartKind::ColumnClustered);
    assert_eq!(legend_entries(&chart(ChartKind::ColumnClustered), &d).len(), 3);
    assert_eq!(legend_entries(&chart(ChartKind::Pie), &d).len(), 6);
    assert_eq!(legend_entries(&chart(ChartKind::Waterfall), &d).len(), 3);
    assert_eq!(legend_entries(&chart(ChartKind::Histogram), &d).len(), 0);
    assert_eq!(legend_entries(&chart(ChartKind::Pareto), &d).len(), 2);
    let mut c = chart(ChartKind::Line);
    c.legend = LegendPos::None;
    assert!(legend_entries(&c, &d).is_empty());
}

#[test]
fn nice_axis() {
    let s = nice_scale(0.0, 61870.0, true);
    assert_eq!((s.min, s.max, s.step), (0.0, 70000.0, 10000.0));
    let s = nice_scale(0.0, 100.0, true);
    assert_eq!((s.min, s.max, s.step), (0.0, 120.0, 20.0));
    let s = nice_scale(-4000.0, 31000.0, true);
    assert!(s.min < -4000.0 && s.min >= -10000.0 && s.max >= 31000.0);
    // All zero.
    let s = nice_scale(0.0, 0.0, true);
    assert_eq!((s.min, s.max), (0.0, 1.0));
    // Far from zero: no forced zero.
    let s = nice_scale(50.0, 55.0, false);
    assert!(s.min >= 45.0 && s.max <= 60.0, "{s:?}");
    // Close to zero: zero included.
    assert_eq!(nice_scale(10.0, 90.0, false).min, 0.0);
    // Negative only.
    let s = nice_scale(-80.0, -10.0, false);
    assert_eq!(s.max, 0.0);
    assert!(s.min <= -80.0);
    for (lo, hi) in [(0.0, 1e-300), (-1e308, 1e308), (f64::NAN, 5.0), (0.001, 0.0013), (3.0, 3.0), (-7.0, -7.0), (1e15, 1e15 + 1.0)] {
        let s = nice_scale(lo, hi, false);
        assert!(s.min.is_finite() && s.max.is_finite() && s.step.is_finite() && s.max > s.min && s.step > 0.0, "{lo} {hi} {s:?}");
        let n = s.ticks().len();
        assert!((2..=51).contains(&n));
    }
    // Ticks count in 4..=10 for typical data.
    for hi in [1.0, 7.0, 13.0, 99.0, 250.0, 1234.0, 61870.0, 999999.0] {
        let n = nice_scale(0.0, hi, true).ticks().len();
        assert!((4..=10).contains(&n), "{hi}: {n}");
    }
}

#[test]
fn axis_labels_use_number_format() {
    assert_eq!(format_number(40000.0, "$#,##0", Some(10000.0)), "$40,000");
    assert_eq!(format_number(0.30000000000000004, "General", Some(0.1)), "0.3");
    assert_eq!(format_number(1e-17, "General", Some(0.2)), "0");
    let c = chart(ChartKind::ColumnClustered);
    let prims = render(&c, &sample(ChartKind::ColumnClustered), 640.0, 400.0, &ApproxMeasure);
    let t = texts(&prims);
    assert!(t.contains(&"$70,000"), "{t:?}");
    assert!(t.contains(&"$40,000"));
}

#[test]
fn resolve_from_workbook() {
    let mut wb = Workbook::new();
    let cur = wb.styles.intern(Style { num_fmt: gridcraft_model::NumFmt(Arc::from("$#,##0")), ..Style::default() });
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "Sales".into();
        s.set_value(CellRef::new(0, 1), Value::from("Revenue"));
        for (i, (q, v)) in [("Q1", 100.0), ("Q2", 250.0), ("Q3", 175.0)].iter().enumerate() {
            let r = i as u32 + 1;
            s.set_value(CellRef::new(r, 0), Value::from(*q));
            s.set_value(CellRef::new(r, 1), Value::Number(*v));
            s.set_style(CellRef::new(r, 1), cur);
        }
        s.set_value(CellRef::new(2, 2), Value::Number(5.0));
    }
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![
        Series {
            name: Some("Sales!$B$1".into()),
            categories: Some("Sales!$A$2:$A$4".into()),
            values: "Sales!$B$2:$B$4".into(),
            bubble_sizes: None,
            color: None,
            secondary: false,
            kind: None,
            quartiles: Default::default(),
            smooth: false,
            trendlines: Vec::new(),
            // References use their cells' format, whatever the series says.
            number_format: Some("0%".into()),
            innermost_categories: false,
        },
        Series {
            name: None,
            categories: None,
            values: "=Sales!$C$2:$C$4".into(),
            bubble_sizes: None,
            color: Some(Color::rgb(1, 2, 3)),
            secondary: true,
            kind: None,
            quartiles: Default::default(),
            smooth: false,
            trendlines: Vec::new(),
            number_format: None,
            innermost_categories: false,
        },
        Series {
            name: Some("Literal".into()),
            categories: None,
            values: "{1,2,3,4}".into(),
            bubble_sizes: None,
            color: None,
            secondary: false,
            kind: None,
            quartiles: Default::default(),
            smooth: false,
            trendlines: Vec::new(),
            number_format: Some("0.0%".into()),
            innermost_categories: false,
        },
    ];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.categories, vec!["Q1", "Q2", "Q3"]);
    assert_eq!(d.series.len(), 3);
    let s0 = &d.series[0];
    assert_eq!(s0.name, "Revenue");
    assert_eq!(s0.values, vec![Some(100.0), Some(250.0), Some(175.0)]);
    assert_eq!(s0.number_format, "$#,##0");
    assert_eq!(s0.color, series_color(&wb.theme, 0));
    let t = wb.theme.colors[4];
    assert_eq!(s0.color, [(t >> 16) as u8, (t >> 8) as u8, t as u8, 255]);
    let s1 = &d.series[1];
    assert_eq!(s1.name, "Series2");
    assert_eq!(s1.values, vec![None, Some(5.0), None]);
    assert_eq!(s1.color, [1, 2, 3, 255]);
    assert!(s1.secondary);
    assert_eq!(d.series[2].name, "Literal");
    assert_eq!(d.series[2].values.len(), 4);
    assert_eq!(d.series[2].number_format, "0.0%");

    // Default categories.
    c.series.remove(0);
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.categories, vec!["1", "2", "3", "4"]);

    // Combo kinds and scatter X values.
    let mut c = chart(ChartKind::Combo);
    c.series = vec![
        Series {
            name: None,
            categories: None,
            values: "Sales!B2:B4".into(),
            bubble_sizes: None,
            color: None,
            secondary: false,
            kind: None,
            quartiles: Default::default(),
            smooth: false,
            trendlines: Vec::new(),
            number_format: None,
            innermost_categories: false,
        },
        Series {
            name: None,
            categories: None,
            values: "Sales!B2:B4".into(),
            bubble_sizes: None,
            color: None,
            secondary: true,
            kind: None,
            quartiles: Default::default(),
            smooth: false,
            trendlines: Vec::new(),
            number_format: None,
            innermost_categories: false,
        },
    ];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series[0].kind, ChartKind::ColumnClustered);
    assert_eq!(d.series[1].kind, ChartKind::Line);
    let mut c = chart(ChartKind::Bubble);
    c.series = vec![Series {
        name: None,
        categories: Some("Sales!B2:B4".into()),
        values: "Sales!B2:B4".into(),
        bubble_sizes: Some("{1,2,3}".into()),
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        number_format: None,
        innermost_categories: false,
    }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series[0].x.as_ref().map(|x| x.len()), Some(3));
    assert_eq!(d.series[0].sizes, Some(vec![Some(1.0), Some(2.0), Some(3.0)]));

    // Bad formulas never panic.
    let mut c = chart(ChartKind::Line);
    c.series = vec![Series {
        name: Some("=Nope!A1".into()),
        categories: Some("((".into()),
        values: "Missing!A1:A3".into(),
        bubble_sizes: Some("".into()),
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        number_format: None,
        innermost_categories: false,
    }];
    let d = resolve(&wb, 7, &c);
    assert_eq!(d.series.len(), 1);
    let _ = render(&c, &d, 300.0, 200.0, &ApproxMeasure);
}

#[test]
fn palette_beyond_six_series() {
    let theme = gridcraft_model::Theme::default();
    let p = default_palette(&theme, 14);
    assert_eq!(p.len(), 14);
    assert_ne!(p[0], p[6]);
    assert_ne!(p[6], p[12]);
}

#[test]
fn scatter_with_text_x_values_numbers_the_points() {
    let mut wb = Workbook::new();
    let s = wb.sheet_mut(0).unwrap();
    for (i, (label, v)) in [("North", 3.0), ("South", 5.0), ("East", 4.0)].iter().enumerate() {
        s.set_value(CellRef::new(i as u32, 0), Value::from(*label));
        s.set_value(CellRef::new(i as u32, 1), Value::Number(*v));
        s.set_value(CellRef::new(i as u32, 2), Value::Number(i as f64 * 10.0));
    }
    for kind in [ChartKind::Scatter, ChartKind::ScatterLines, ChartKind::Bubble] {
        let mut c = chart(kind);
        c.series = vec![Series { categories: Some("Sheet1!$A$1:$A$3".into()), values: "Sheet1!$B$1:$B$3".into(), ..Default::default() }];
        let d = resolve(&wb, 0, &c);
        assert_eq!(d.series[0].x, None, "{kind:?}");
        let prims = render(&c, &d, 400.0, 300.0, &ApproxMeasure);
        let empty =
            render(&c, &ChartData { category_levels: vec![], palette: vec![], categories: vec![], series: vec![] }, 400.0, 300.0, &ApproxMeasure);
        assert!(prims.len() > empty.len() + 2, "{kind:?} draws its points");
        // Numeric X values are kept.
        c.series[0].categories = Some("Sheet1!$C$1:$C$3".into());
        assert_eq!(resolve(&wb, 0, &c).series[0].x, Some(vec![Some(0.0), Some(10.0), Some(20.0)]));
    }
}

fn pixel(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

#[test]
fn rasterize_bar_center_has_bar_color() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = false;
    let d = sample(ChartKind::ColumnClustered);
    let (w, h) = (640u32, 400u32);
    let prims = render(&c, &d, w as f32, h as f32, &ApproxMeasure);
    let img = rasterize(&prims, w, h, [255, 255, 255, 255]);
    assert_eq!(img.len(), (w * h * 4) as usize);
    // Find the bars of the East series (tallest) and check their centres.
    let east = d.series[1].color;
    let bars: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { x, y, w, h, fill: Some(f), .. } if *f == east && *w > 10.0 => Some((*x, *y, *w, *h)),
            _ => None,
        })
        .collect();
    assert_eq!(bars.len(), 6);
    for (x, y, bw, bh) in bars {
        let px = pixel(&img, w, (x + bw / 2.0) as u32, (y + bh / 2.0) as u32);
        assert_eq!(px, east);
    }
    // Primitive-level checks.
    let img = rasterize(&[Prim::Circle { cx: 10.0, cy: 10.0, r: 5.0, fill: Some([255, 0, 0, 255]), stroke: None }], 20, 20, [0, 0, 0, 0]);
    assert_eq!(pixel(&img, 20, 10, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&img, 20, 0, 0)[3], 0);
    let wedge = Prim::Wedge {
        cx: 50.0,
        cy: 50.0,
        r_outer: 40.0,
        r_inner: 20.0,
        a0: 0.0,
        a1: std::f32::consts::FRAC_PI_2,
        fill: [0, 0, 255, 255],
        stroke: None,
    };
    let img = rasterize(&[wedge], 100, 100, [255, 255, 255, 255]);
    assert_eq!(pixel(&img, 100, 79, 30), [0, 0, 255, 255]); // upper-right quadrant ring
    assert_eq!(pixel(&img, 100, 50, 50), [255, 255, 255, 255]); // hole
    assert_eq!(pixel(&img, 100, 25, 70), [255, 255, 255, 255]); // other quadrant
    assert!(rasterize(&[], 0, 10, [0; 4]).is_empty());
    assert!(rasterize(&[], 100_000, 100_000, [0; 4]).is_empty());
}

#[test]
fn rasterize_does_not_panic_on_negative_rect_extents() {
    let red = [255, 0, 0, 255];
    for (w, h) in [(-10.0, 10.0), (10.0, -10.0), (-10.0, -10.0), (f32::NAN, f32::NAN)] {
        let rect = Prim::Rect { x: 5.0, y: 5.0, w, h, fill: Some(red), stroke: Some((red, 2.0)), radius: 0.0 };
        let img = rasterize(&[rect], 20, 20, [0, 0, 0, 0]);
        assert_eq!(img.len(), 20 * 20 * 4);
    }
}

#[test]
fn pie_starts_at_twelve_clockwise() {
    let c = chart(ChartKind::Pie);
    let d = sample(ChartKind::Pie);
    let prims = render(&c, &d, 400.0, 400.0, &ApproxMeasure);
    let wedges: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { a0, a1, r_inner, stroke, .. } => Some((*a0, *a1, *r_inner, *stroke)),
            _ => None,
        })
        .collect();
    assert_eq!(wedges.len(), 6);
    assert_eq!(wedges[0].0, 0.0);
    assert!(wedges.windows(2).all(|w| w[1].0 >= w[0].1 - 1e-4));
    assert!((wedges[5].1 - std::f32::consts::TAU).abs() < 1e-3);
    assert!(wedges.iter().all(|w| w.2 == 0.0 && w.3.map(|s| s.0) == Some([255; 4])));
    let mut c = chart(ChartKind::Doughnut);
    c.hole_size = 50;
    let mut d = sample(ChartKind::Doughnut);
    d.series.truncate(1);
    let prims = render(&c, &d, 400.0, 400.0, &ApproxMeasure);
    let ok = prims.iter().any(|p| matches!(p, Prim::Wedge { r_outer, r_inner, .. } if (r_inner / r_outer - 0.5).abs() < 1e-3));
    assert!(ok);
}

#[test]
fn negative_values_put_axis_below_zero() {
    let c = chart(ChartKind::ColumnClustered);
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec![],
        series: vec![series("N", &[-5.0, 3.0, -2.0], [1, 2, 3, 255], ChartKind::ColumnClustered)],
    };
    let prims = render(&c, &d, 400.0, 300.0, &ApproxMeasure);
    let t = texts(&prims);
    assert!(t.iter().any(|s| s.starts_with('-') || s.starts_with("($") || s.starts_with("-$")), "{t:?}");
    assert!(t.contains(&"1") && t.contains(&"3"), "default categories: {t:?}");
}

#[test]
fn edge_cases_never_panic() {
    let m = ApproxMeasure;
    let empty = ChartData::default();
    let zeros = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec!["a".into(), "b".into()],
        series: vec![series("z", &[0.0, 0.0], [0, 0, 0, 255], ChartKind::Line)],
    };
    let weird = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec![String::new(); 3],
        series: vec![SeriesData {
            name: "w".repeat(500),
            values: vec![Some(f64::NAN), Some(f64::INFINITY), None, Some(-1e308), Some(1e308)],
            x: Some(vec![Some(f64::NAN)]),
            sizes: Some(vec![Some(-1.0), Some(0.0)]),
            ..SeriesData::default()
        }],
    };
    for kind in ALL_KINDS {
        let c = chart(kind);
        for d in [&empty, &zeros, &weird] {
            for (w, h) in [(0.0, 0.0), (-5.0, 100.0), (f32::NAN, 10.0), (1.0, 1.0), (20.0, 15.0), (640.0, 400.0), (5000.0, 30.0), (1e6, 1e6)] {
                let p = render(&c, d, w, h, &m);
                if !(w > 0.0 && h > 0.0) || w.is_nan() {
                    assert!(p.is_empty());
                } else {
                    assert_sane(&p, w, h);
                }
            }
        }
    }
}

#[test]
fn thousands_of_points_are_decimated() {
    let n = 50_000;
    let vals: Vec<f64> = (0..n).map(|i| ((i as f64) * 0.01).sin() * 100.0 + i as f64 * 0.001).collect();
    let mut c = chart(ChartKind::Line);
    c.data_labels = true;
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec![],
        series: vec![series("big", &vals, [9, 9, 9, 255], ChartKind::Line)],
    };
    let prims = render(&c, &d, 800.0, 400.0, &ApproxMeasure);
    let max_line = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { pts, .. } => Some(pts.len()),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    assert!(max_line > 10 && max_line <= 4 * 2000, "{max_line}");
    assert!(prims.len() < 10_000);
    for kind in [ChartKind::Scatter, ChartKind::Histogram, ChartKind::AreaStacked, ChartKind::BoxWhisker] {
        let p = render(&chart(kind), &d, 800.0, 400.0, &ApproxMeasure);
        assert_sane(&p, 800.0, 400.0);
    }
}

#[test]
fn smooth_line_adds_interpolated_points_and_keeps_endpoints() {
    let m = ApproxMeasure;
    let cats = ["a", "b", "c", "d"].map(String::from).to_vec();
    let line_pts = |smooth: bool, m: &ApproxMeasure| -> usize {
        let mut s = series("L", &[1.0, 5.0, 2.0, 6.0], [10, 20, 30, 255], ChartKind::Line);
        s.smooth = smooth;
        let d = ChartData { category_levels: vec![], palette: vec![], categories: cats.clone(), series: vec![s] };
        render(&chart(ChartKind::Line), &d, 600.0, 400.0, m)
            .iter()
            .filter_map(|p| match p {
                Prim::Line { pts, .. } => Some(pts.len()),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    };
    let straight = line_pts(false, &m);
    let curved = line_pts(true, &m);
    assert_eq!(straight, 4, "straight polyline keeps one point per datum");
    assert!(curved > straight, "smooth line interpolates extra points: {curved} vs {straight}");
    // Rendering either way must stay finite and inside the canvas.
    let mut s = series("L", &[1.0, 5.0, 2.0, 6.0], [10, 20, 30, 255], ChartKind::Line);
    s.smooth = true;
    let d = ChartData { category_levels: vec![], palette: vec![], categories: cats, series: vec![s] };
    assert_sane(&render(&chart(ChartKind::Line), &d, 600.0, 400.0, &m), 600.0, 400.0);
}

#[test]
fn smooth_line_splits_at_gaps() {
    let m = ApproxMeasure;
    let mut s = series("L", &[1.0, 5.0, 2.0, 6.0], [10, 20, 30, 255], ChartKind::Line);
    s.smooth = true;
    s.values[1] = None; // gap between two data points
    let d = ChartData { category_levels: vec![], palette: vec![], categories: vec!["a".into(), "b".into(), "c".into(), "d".into()], series: vec![s] };
    let prims = render(&chart(ChartKind::Line), &d, 600.0, 400.0, &m);
    // Two separate runs (before/after the gap) → at least two line primitives.
    let lines = prims.iter().filter(|p| matches!(p, Prim::Line { .. })).count();
    assert!(lines >= 2, "a gap must split the smoothed line into runs, got {lines}");
    assert_sane(&prims, 600.0, 400.0);
}

/// Small deterministic PRNG (xorshift) for the fuzz test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f64 {
        (self.next() % 1_000_000) as f64 / 1_000_000.0
    }
}

#[test]
fn fuzz_random_data_and_sizes() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let m = ApproxMeasure;
    for iter in 0..400 {
        let kind = ALL_KINDS[(r.next() % ALL_KINDS.len() as u64) as usize];
        let nser = (r.next() % 6) as usize;
        let npts = (r.next() % 40) as usize;
        let mag = 10f64.powi((r.next() % 30) as i32 - 10);
        let val = |r: &mut Rng| -> Option<f64> {
            match r.next() % 12 {
                0 => None,
                1 => Some(f64::NAN),
                2 => Some(0.0),
                3 => Some(-r.f() * mag),
                _ => Some(r.f() * mag),
            }
        };
        let series: Vec<SeriesData> = (0..nser)
            .map(|i| SeriesData {
                name: format!("S{i}"),
                values: (0..npts).map(|_| val(&mut r)).collect(),
                x: if r.next().is_multiple_of(2) { Some((0..npts).map(|_| val(&mut r)).collect()) } else { None },
                sizes: if r.next().is_multiple_of(2) { Some((0..npts).map(|_| val(&mut r)).collect()) } else { None },
                color: [(r.next() % 256) as u8, 100, 50, 255],
                kind: ALL_KINDS[(r.next() % ALL_KINDS.len() as u64) as usize],
                secondary: r.next().is_multiple_of(3),
                smooth: r.next().is_multiple_of(4),
                trendlines: (0..r.next() % 3)
                    .map(|_| TrendlineData {
                        spec: Trendline {
                            kind: [
                                TrendlineKind::Linear,
                                TrendlineKind::Exponential,
                                TrendlineKind::Logarithmic,
                                TrendlineKind::Polynomial((r.next() % 8) as u8),
                                TrendlineKind::Power,
                                TrendlineKind::MovingAverage((r.next() % 6) as u32),
                            ][(r.next() % 6) as usize],
                            forward: [0.0, 1.5, -2.0, f64::NAN, 1e300][(r.next() % 5) as usize],
                            backward: [0.0, 0.5, f64::INFINITY][(r.next() % 3) as usize],
                            intercept: [None, Some(0.0), Some(-5.0), Some(f64::NAN)][(r.next() % 4) as usize],
                            display_equation: r.next().is_multiple_of(2),
                            display_r_squared: r.next().is_multiple_of(2),
                            width: [None, Some(0.0), Some(f32::NAN), Some(3.0)][(r.next() % 4) as usize],
                            ..Trendline::default()
                        },
                        color: [0, 0, 0, 255],
                    })
                    .collect(),
                number_format: ["General", "$#,##0", "0.00%", "yyyy-mm-dd", "#,##0.0;[Red]-#,##0.0", "@"][(r.next() % 6) as usize].into(),
                point_number_formats: Vec::new(),
            })
            .collect();
        let ncat = (r.next() % 50) as usize;
        let d = ChartData {
            category_levels: vec![],
            palette: vec![],
            categories: (0..ncat).map(|i| "c".repeat(i % 7) + &i.to_string()).collect(),
            series,
        };
        let mut c = chart(kind);
        c.legend = [LegendPos::None, LegendPos::Bottom, LegendPos::Top, LegendPos::Left, LegendPos::Right][(r.next() % 5) as usize];
        c.data_labels = r.next().is_multiple_of(2);
        c.gridlines = r.next().is_multiple_of(2);
        if r.next().is_multiple_of(3) {
            c.title = None;
        }
        let w = [0.0, -3.0, 1.0, 12.0, 80.0, 320.0, 1200.0][(r.next() % 7) as usize] as f32 + r.f() as f32 * 10.0;
        let h = [0.0, 2.0, 30.0, 200.0, 900.0][(r.next() % 5) as usize] as f32 + r.f() as f32 * 10.0;
        let p = render(&c, &d, w, h, &m);
        if w >= 1.0 && h >= 1.0 {
            assert_sane(&p, w, h);
        }
        if iter % 20 == 0 && w >= 1.0 && h >= 1.0 && w < 2000.0 && h < 2000.0 {
            let img = rasterize(&p, w as u32, h as u32, [255; 4]);
            assert_eq!(img.len(), (w as u32 * h as u32 * 4) as usize);
        }
        let vals: Vec<Option<f64>> = (0..npts).map(|_| val(&mut r)).collect();
        for k in [SparklineKind::Line, SparklineKind::Column, SparklineKind::WinLoss] {
            let sp = render_sparkline(k, &vals, [0, 0, 0, 255], r.next().is_multiple_of(2), w, h);
            if w >= 1.0 && h >= 1.0 {
                assert_sane(&sp, w.max(1.0), h.max(1.0));
            }
        }
    }
}

#[test]
fn sparklines() {
    let v = [Some(1.0), Some(-2.0), None, Some(4.0), Some(0.0), Some(3.0)];
    let line = render_sparkline(SparklineKind::Line, &v, [1, 2, 3, 255], true, 60.0, 16.0);
    assert_eq!(line.iter().filter(|p| matches!(p, Prim::Line { .. })).count(), 2);
    assert_eq!(line.iter().filter(|p| matches!(p, Prim::Circle { .. })).count(), 5);
    assert_sane(&line, 60.0, 16.0);
    let col = render_sparkline(SparklineKind::Column, &v, [1, 2, 3, 255], false, 60.0, 16.0);
    assert_eq!(col.len(), 5);
    assert_sane(&col, 60.0, 16.0);
    let wl = render_sparkline(SparklineKind::WinLoss, &v, [1, 2, 3, 255], false, 60.0, 16.0);
    assert_eq!(wl.len(), 4);
    assert!(render_sparkline(SparklineKind::Line, &v, [0; 4], false, 0.0, 10.0).is_empty());
    assert!(render_sparkline(SparklineKind::Line, &[], [0; 4], false, 10.0, 10.0).is_empty());
}

// ---------------------------------------------------------------- trendlines

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + b.abs())
}

fn fit(kind: TrendlineKind, pts: &[(f64, f64)]) -> crate::trend::TrendFit {
    crate::trend::fit_trendline(&Trendline { kind, ..Trendline::default() }, pts).expect("fits")
}

#[test]
fn linear_trendline_matches_least_squares() {
    // Slope 0.6, intercept 2.2, R² = 1 - 2.4 / 6.
    let f = fit(TrendlineKind::Linear, &[(1.0, 2.0), (2.0, 4.0), (3.0, 5.0), (4.0, 4.0), (5.0, 5.0)]);
    assert!(close(f.coef[0], 2.2) && close(f.coef[1], 0.6), "{:?}", f.coef);
    assert!(close(f.r2.unwrap(), 0.6));
    assert_eq!(f.equation(), "y = 0.6x + 2.2");
    assert_eq!(f.r_squared(), "R² = 0.6");
    assert!(close(f.eval(10.0).unwrap(), 8.2));
    let down = fit(TrendlineKind::Linear, &[(0.0, 1.0), (1.0, -1.0), (2.0, -3.0)]);
    assert_eq!(down.equation(), "y = -2x + 1");
}

#[test]
fn set_intercept_fits_through_it() {
    // Through the origin: slope Σxy / Σx² = 30 / 14; R² against the uncentred total.
    let pts = [(1.0, 2.0), (2.0, 5.0), (3.0, 6.0)];
    let f = crate::trend::fit_trendline(&Trendline { intercept: Some(0.0), ..Trendline::default() }, &pts).unwrap();
    assert!(close(f.coef[0], 0.0) && close(f.coef[1], 15.0 / 7.0), "{:?}", f.coef);
    let ss_res: f64 = pts.iter().map(|(x, y)| (y - 15.0 / 7.0 * x).powi(2)).sum();
    assert!(close(f.r2.unwrap(), 1.0 - ss_res / 65.0));
    let q = crate::trend::fit_trendline(
        &Trendline { kind: TrendlineKind::Polynomial(2), intercept: Some(2.0), ..Trendline::default() },
        &[(1.0, 0.0), (2.0, 0.0), (3.0, 2.0), (4.0, 6.0)],
    )
    .unwrap();
    assert!(close(q.coef[0], 2.0) && close(q.coef[1], -3.0) && close(q.coef[2], 1.0), "{:?}", q.coef);
}

#[test]
fn transformed_trendlines_recover_their_curves() {
    let xs: [f64; 6] = [0.5, 1.0, 2.0, 3.0, 4.5, 6.0];
    let e = fit(TrendlineKind::Exponential, &xs.map(|x| (x, 3.0 * (0.5 * x).exp())));
    assert!(close(e.coef[0].exp(), 3.0) && close(e.coef[1], 0.5));
    assert_eq!(e.equation(), "y = 3e^(0.5x)");
    let l = fit(TrendlineKind::Logarithmic, &xs.map(|x| (x, 2.0 * x.ln() + 1.0)));
    assert!(close(l.coef[1], 2.0) && close(l.coef[0], 1.0));
    assert_eq!(l.equation(), "y = 2ln(x) + 1");
    let p = fit(TrendlineKind::Power, &xs.map(|x| (x, 4.0 * x.powf(1.5))));
    assert!(close(p.coef[0].exp(), 4.0) && close(p.coef[1], 1.5));
    assert_eq!(p.equation(), "y = 4x^1.5");
    assert!(close(p.r2.unwrap(), 1.0));
    assert_eq!(p.eval(-1.0), None, "power is undefined left of zero");
    // Points the transform can't take are skipped, as Excel documents.
    let skip = fit(TrendlineKind::Exponential, &[(1.0, 2.0f64.exp()), (2.0, 0.0), (3.0, -4.0), (4.0, 8.0f64.exp())]);
    assert!(close(skip.coef[1], 2.0) && close(skip.coef[0], 0.0), "{:?}", skip.coef);
    assert!(
        crate::trend::fit_trendline(&Trendline { kind: TrendlineKind::Power, ..Trendline::default() }, &[(-1.0, 1.0), (0.0, 2.0), (3.0, 3.0)])
            .is_none()
    );
}

#[test]
fn polynomial_trendlines_are_stable() {
    let q = fit(TrendlineKind::Polynomial(2), &[0.0, 1.0, 2.0, 3.0, 4.0].map(|x| (x, x * x - 3.0 * x + 2.0)));
    assert!(close(q.coef[0], 2.0) && close(q.coef[1], -3.0) && close(q.coef[2], 1.0), "{:?}", q.coef);
    assert_eq!(q.equation(), "y = x² - 3x + 2");
    // Year-valued x would make the raw normal equations hopelessly ill-conditioned.
    let curve = |x: f64| {
        let t = x - 2000.0;
        0.001 * t.powi(6) - 0.02 * t.powi(5) + 0.1 * t.powi(3) - t + 7.0
    };
    let years: Vec<(f64, f64)> = (2001..=2012).map(|x| (f64::from(x), curve(f64::from(x)))).collect();
    let six = fit(TrendlineKind::Polynomial(6), &years);
    for x in [2001.0, 2006.5, 2012.0, 2014.0] {
        let (got, want) = (six.eval(x).unwrap(), curve(x));
        assert!((got - want).abs() <= 1e-6 * (1.0 + want.abs()), "{x}: {got} vs {want}");
    }
    assert!(six.r2.unwrap() > 0.999_999);
}

#[test]
fn degenerate_trendlines_fit_nothing() {
    let lin = |pts: &[(f64, f64)]| crate::trend::fit_trendline(&Trendline::default(), pts);
    assert!(lin(&[]).is_none());
    assert!(lin(&[(1.0, 1.0)]).is_none());
    assert!(lin(&[(2.0, 1.0), (2.0, 5.0), (2.0, 3.0)]).is_none(), "all x equal is singular");
    assert!(lin(&[(f64::NAN, 1.0), (1.0, f64::INFINITY), (2.0, 3.0)]).is_none());
    assert!(
        crate::trend::fit_trendline(&Trendline { kind: TrendlineKind::Polynomial(3), ..Trendline::default() }, &[(1.0, 1.0), (2.0, 4.0), (3.0, 9.0)])
            .is_none()
    );
    assert!(
        crate::trend::fit_trendline(&Trendline { kind: TrendlineKind::MovingAverage(2), ..Trendline::default() }, &[(1.0, 1.0), (2.0, 2.0)])
            .is_none()
    );
    let flat = lin(&[(1.0, 4.0), (2.0, 4.0), (3.0, 4.0)]).unwrap();
    assert_eq!((flat.equation(), flat.r2), ("y = 4".to_string(), None));
    assert!(lin(&[(0.0, 1e300), (1.0, -1e300), (2.0, 1e300)]).is_none_or(|f| f.coef.iter().all(|c| c.is_finite())));
}

#[test]
fn moving_average_and_labels() {
    let pts = [(1.0, 1.0), (2.0, 2.0), (3.0, 6.0), (4.0, f64::NAN), (5.0, 4.0)];
    assert_eq!(crate::trend::moving_average(&pts, 2), vec![(2.0, 1.5), (3.0, 4.0), (5.0, 5.0)]);
    assert_eq!(crate::trend::moving_average(&pts, 3), vec![(3.0, 3.0), (5.0, 4.0)]);
    assert!(crate::trend::moving_average(&pts, 9).is_empty());
    assert_eq!(crate::trend::num_text(0.000012345), "1.2345E-05");
    assert_eq!(crate::trend::num_text(-0.00001), "-1E-05");
    assert_eq!(crate::trend::num_text(1234.56789), "1234.5679");
    assert_eq!(crate::trend::auto_name(TrendlineKind::MovingAverage(3), "Sales"), "3 per. Mov. Avg. (Sales)");
    assert_eq!(crate::trend::auto_name(TrendlineKind::Exponential, "Sales"), "Expon. (Sales)");
}

fn lines_of(prims: &[Prim], color: Rgba) -> Vec<&Vec<[f32; 2]>> {
    prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { pts, color: c, .. } if *c == color => Some(pts),
            _ => None,
        })
        .collect()
}

#[test]
fn line_chart_draws_trendline_forecast_and_labels() {
    let m = ApproxMeasure;
    let tc: Rgba = [1, 2, 3, 255];
    let mut s = series("Sales", &[9.0, 7.0, 5.0, 3.0], [10, 20, 30, 255], ChartKind::Line);
    s.trendlines =
        vec![TrendlineData { spec: Trendline { forward: 1.0, display_equation: true, display_r_squared: true, ..Trendline::default() }, color: tc }];
    let d =
        ChartData { category_levels: vec![], palette: vec![], categories: ["a", "b", "c", "d"].map(String::from).to_vec(), series: vec![s.clone()] };
    let mut c = chart(ChartKind::Line);
    c.legend = LegendPos::None; // keeps legend swatches out of the line counts
    let prims = render(&c, &d, 600.0, 400.0, &m);
    assert_sane(&prims, 600.0, 400.0);
    let data = lines_of(&prims, [10, 20, 30, 255]);
    let trend = lines_of(&prims, tc);
    assert_eq!((data.len(), trend.len()), (1, 1));
    let (d0, dn) = (data[0][0], data[0][3]);
    let (t0, tn) = (trend[0][0], *trend[0].last().unwrap());
    // Exact data: the trendline starts on the first point and runs through the last,
    // then on one more category (the forecast slot).
    assert!((t0[0] - d0[0]).abs() < 0.01 && (t0[1] - d0[1]).abs() < 0.01, "{t0:?} vs {d0:?}");
    let step = (dn[0] - d0[0]) / 3.0;
    assert!((tn[0] - (dn[0] + step)).abs() < 0.01, "forecast end {tn:?}, last point {dn:?}");
    assert!(tn[1] > dn[1], "keeps falling past the data");
    let t = texts(&prims);
    assert!(t.contains(&"y = -2x + 11") && t.contains(&"R² = 1"), "{t:?}");
    assert!(legend_entries(&chart(ChartKind::Line), &d).iter().any(|(n, col, sw)| n == "Linear (Sales)" && *col == tc && *sw == Swatch::Line));
    // Not on chart kinds Excel doesn't offer trendlines on.
    let pie = render(&chart(ChartKind::Pie), &d, 600.0, 400.0, &m);
    assert!(lines_of(&pie, tc).is_empty());
    // One point: nothing to fit, nothing drawn.
    s.values.truncate(1);
    let one = ChartData { category_levels: vec![], palette: vec![], categories: vec!["a".into()], series: vec![s] };
    assert!(lines_of(&render(&c, &one, 600.0, 400.0, &m), tc).is_empty());
}

#[test]
fn scatter_trendlines_use_x_values_and_stay_in_the_plot() {
    let m = ApproxMeasure;
    let xs = [1.0, 2.0, 4.0, 8.0];
    let mut s = series("P", &xs.map(|x| 4.0 * x * x), [10, 20, 30, 255], ChartKind::Scatter);
    s.x = Some(xs.iter().map(|x| Some(*x)).collect());
    let colors: [Rgba; 3] = [[1, 0, 0, 255], [2, 0, 0, 255], [3, 0, 0, 255]];
    s.trendlines = vec![
        TrendlineData {
            spec: Trendline { kind: TrendlineKind::Power, backward: 0.5, display_equation: true, ..Trendline::default() },
            color: colors[0],
        },
        // A steep exponential leaves the plot box and is clipped to it.
        TrendlineData { spec: Trendline { kind: TrendlineKind::Exponential, forward: 30.0, ..Trendline::default() }, color: colors[1] },
        TrendlineData { spec: Trendline { kind: TrendlineKind::MovingAverage(2), ..Trendline::default() }, color: colors[2] },
    ];
    let d = ChartData { category_levels: vec![], palette: vec![], categories: vec![], series: vec![s] };
    let mut c = chart(ChartKind::Scatter);
    c.legend = LegendPos::None;
    let prims = render(&c, &d, 600.0, 400.0, &m);
    assert_sane(&prims, 600.0, 400.0);
    for c in colors {
        assert!(!lines_of(&prims, c).is_empty(), "{c:?} not drawn");
    }
    assert_eq!(lines_of(&prims, colors[2])[0].len(), 3, "moving average: one point per full window");
    assert!(texts(&prims).contains(&"y = 4x^2"));
}

#[test]
fn treemap_and_histogram_shapes() {
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        series: vec![series("t", &[6.0, 6.0, 4.0, 3.0], [10, 20, 30, 255], ChartKind::Treemap)],
    };
    let mut c = chart(ChartKind::Treemap);
    c.title = None;
    c.legend = LegendPos::None;
    let prims = render(&c, &d, 600.0, 400.0, &ApproxMeasure);
    let rects: Vec<f32> = prims
        .iter()
        .skip(1)
        .filter_map(|p| match p {
            Prim::Rect { w, h, .. } => Some(w * h),
            _ => None,
        })
        .collect();
    assert_eq!(rects.len(), 4);
    // Areas proportional to values.
    assert!((rects[0] / rects[3] - 2.0).abs() < 0.05, "{rects:?}");

    let vals: Vec<f64> = (0..100).map(|i| i as f64).collect();
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec![],
        series: vec![series("h", &vals, [10, 20, 30, 255], ChartKind::Histogram)],
    };
    let prims = render(&chart(ChartKind::Histogram), &d, 600.0, 400.0, &ApproxMeasure);
    let bins = prims.iter().filter(|p| matches!(p, Prim::Rect { fill: Some([10, 20, 30, 255]), .. })).count();
    assert_eq!(bins, 10);
}

#[test]
fn histogram_boundary_values_match_interval_labels() {
    let heights = |vals: &[f64]| -> Vec<f32> {
        let d = ChartData {
            category_levels: vec![],
            palette: vec![],
            categories: vec![],
            series: vec![series("h", vals, [10, 20, 30, 255], ChartKind::Histogram)],
        };
        let prims = render(&chart(ChartKind::Histogram), &d, 600.0, 400.0, &ApproxMeasure);
        prims.iter().filter_map(|p| if let Prim::Rect { h, fill: Some([10, 20, 30, 255]), .. } = p { Some(*h) } else { None }).collect()
    };
    // Labels are "[0, 7.5]" and "(7.5, 15.0]": 7.5 belongs to the first bar, so the counts are 2 and 1.
    let h = heights(&[0.0, 7.5, 15.0]);
    assert_eq!(h.len(), 2);
    assert!((h[0] / h[1] - 2.0).abs() < 0.01, "{h:?}");
    let h = heights(&[-15.0, -7.5, 0.0]);
    assert!((h[0] / h[1] - 2.0).abs() < 0.01, "{h:?}");
    // A value off the boundary still goes right: [0, 7.5] holds 1, (7.5, 15.0] holds 2.
    let h = heights(&[0.0, 7.75, 15.0]);
    assert!((h[1] / h[0] - 2.0).abs() < 0.01, "{h:?}");
    // Five values, three bins [0,5] (5,10] (10,15]: counts 3, 1, 1.
    let h = heights(&[0.0, 5.0, 5.0, 10.0, 15.0]);
    assert_eq!(h.len(), 3);
    assert!((h[0] / h[1] - 3.0).abs() < 0.01 && (h[1] - h[2]).abs() < 0.01, "{h:?}");
}

#[test]
fn union_series_references_keep_their_source_formats() {
    // A union reference's values come from several cells; each cell's format must apply (and
    // the series format is the first cell's), or source-linked labels fall back to General.
    let mut wb = Workbook::new();
    let decimal = wb.styles.intern(Style { num_fmt: gridcraft_model::NumFmt(Arc::from("0.00")), ..Style::default() });
    {
        let s = wb.sheet_mut(0).unwrap();
        for r in 0..4u32 {
            s.set_value(CellRef::new(r, 1), Value::Number(12.0));
            s.set_style(CellRef::new(r, 1), decimal);
        }
    }
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![Series { values: "(Sheet1!$B$1:$B$2,Sheet1!$B$4)".into(), ..Series::default() }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series[0].values, vec![Some(12.0), Some(12.0), Some(12.0)]);
    assert_eq!(d.series[0].number_format, "0.00", "the series format comes from the first union part");
    let codes: Vec<&str> = d.series[0].point_number_formats.iter().map(|f| &*f.0).collect();
    assert_eq!(codes, ["0.00", "0.00", "0.00"], "each union part keeps its own cell format");
    // A union part that is not a reference (a computed expression) leaves the formats unaligned:
    // the whole per-point collection is abandoned instead of shifting B1's format onto the value 2.
    c.series = vec![Series { values: "(1+1,Sheet1!$B$1)".into(), ..Series::default() }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series[0].values.len(), 2, "both parts are evaluated");
    assert!(d.series[0].point_number_formats.is_empty(), "no shifted per-point formats");
}

#[test]
fn union_series_references() {
    let mut wb = Workbook::new();
    {
        let s = wb.sheet_mut(0).unwrap();
        for (r, (l, v)) in [("a", 1.0), ("b", 2.0), ("Total", 3.0), ("d", 4.0)].iter().enumerate() {
            s.set_value(CellRef::new(r as u32, 0), Value::from(*l));
            s.set_value(CellRef::new(r as u32, 1), Value::Number(*v));
        }
    }
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![Series {
        name: Some("\"Sum of X\"".into()),
        categories: Some("(Sheet1!$A$1:$A$2,Sheet1!$A$4)".into()),
        values: "(Sheet1!$B$1:$B$2,Sheet1!$B$4)".into(),
        ..Series::default()
    }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series[0].values, vec![Some(1.0), Some(2.0), Some(4.0)]);
    assert_eq!(d.series[0].name, "Sum of X");
    assert_eq!(d.categories, vec!["a", "b", "d"]);
    // Deeply nested parentheses from a file are bounded, not a crash.
    c.series[0].values = format!("{}Sheet1!$B$1,Sheet1!$B$2{}", "(".repeat(5000), ")".repeat(5000));
    let _ = resolve(&wb, 0, &c);
}

#[test]
fn box_and_stock_charts_honour_the_gridlines_flag() {
    // Horizontal full-width lines in the gridline colour are the value-axis gridlines.
    let grid: Rgba = [217, 217, 217, 255];
    let is_grid = |p: &Prim| match p {
        Prim::Line { color, pts, .. } => *color == grid && pts.len() == 2 && pts[0][1] == pts[1][1] && pts[1][0] - pts[0][0] > 200.0,
        _ => false,
    };
    let grids = |prims: &[Prim]| prims.iter().filter(|p| is_grid(p)).count();
    for kind in [ChartKind::BoxWhisker, ChartKind::Stock, ChartKind::ColumnClustered] {
        let mut d = sample(kind);
        d.series.push(series("Close", &[10000.0, 12000.0, 9000.0, 14000.0, 20000.0, 16000.0], [90, 90, 90, 255], kind));
        let mut c = chart(kind);
        let on = render(&c, &d, 500.0, 350.0, &ApproxMeasure);
        c.gridlines = false;
        let off = render(&c, &d, 500.0, 350.0, &ApproxMeasure);
        assert!(grids(&on) > 0, "{kind:?}: gridlines on must draw lines");
        assert_eq!(grids(&off), 0, "{kind:?}: gridlines off must hide them");
    }
}

#[test]
fn funnel_value_labels_follow_the_data_labels_flag() {
    let data = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: vec!["a".into(), "b".into(), "c".into()],
        series: vec![series("S", &[11111.0, 22222.0, 33333.0], [20, 96, 130, 255], ChartKind::Funnel)],
    };
    let mut c = chart(ChartKind::Funnel);
    c.data_labels = false;
    let off = render(&c, &data, 500.0, 350.0, &ApproxMeasure);
    c.data_labels = true;
    let on = render(&c, &data, 500.0, 350.0, &ApproxMeasure);
    let values = ["$11,111", "$22,222", "$33,333"];
    for v in values {
        assert!(texts(&on).contains(&v), "{v} missing with labels on");
        assert!(!texts(&off).contains(&v), "{v} drawn with labels off");
    }
    for cat in ["a", "b", "c"] {
        assert!(texts(&off).contains(&cat));
        assert!(texts(&on).contains(&cat));
    }
}

#[test]
fn pie_points_follow_workbook_theme() {
    let mut wb = Workbook::new();
    wb.theme.colors[4] = 0x4F6D8A;
    wb.theme.colors[5] = 0x8AA1B8;
    let mut c = chart(ChartKind::Pie);
    c.series = vec![Series {
        name: None,
        categories: None,
        values: "{5,3}".into(),
        bubble_sizes: None,
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        number_format: None,
        innermost_categories: false,
    }];
    let d = resolve(&wb, 0, &c);
    let expected = vec![series_color(&wb.theme, 0), series_color(&wb.theme, 1)];
    assert_eq!(expected, vec![[0x4F, 0x6D, 0x8A, 0xFF], [0x8A, 0xA1, 0xB8, 0xFF]]);
    let legend: Vec<Rgba> = legend_entries(&c, &d).iter().map(|e| e.1).collect();
    assert_eq!(legend, expected);
    let fills: Vec<Rgba> = render(&c, &d, 480.0, 288.0, &ApproxMeasure)
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { fill, .. } => Some(*fill),
            _ => None,
        })
        .collect();
    assert_eq!(fills, expected);
    for kind in [ChartKind::Doughnut, ChartKind::Treemap, ChartKind::Sunburst] {
        c.kind = kind;
        let legend: Vec<Rgba> = legend_entries(&c, &d).iter().map(|e| e.1).collect();
        assert_eq!(legend, expected, "{kind:?}");
    }
    // Past the 36-colour cycle the points keep following the workbook theme.
    c.kind = ChartKind::Pie;
    c.series[0].values = format!("{{{}}}", ["1"; 40].join(","));
    let d = resolve(&wb, 0, &c);
    let legend: Vec<Rgba> = legend_entries(&c, &d).iter().map(|e| e.1).collect();
    assert_eq!(legend.len(), 40);
    assert_eq!(legend.get(37), Some(&series_color(&wb.theme, 37)));
    assert_ne!(series_color(&wb.theme, 37), series_color(&gridcraft_model::Theme::default(), 37));
}

#[test]
fn area_charts_draw_source_value_labels_only_when_enabled() {
    for kind in [ChartKind::Area, ChartKind::AreaStacked, ChartKind::AreaStacked100] {
        let d = sample(kind);
        let mut c = chart(kind);
        c.data_labels = false;
        let off = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
        c.data_labels = true;
        let on = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
        let count = |p: &[Prim], v: &str| texts(p).iter().filter(|t| **t == v).count();
        // One label per point: 3 series x 6 categories.
        assert_eq!(texts(&on).len(), texts(&off).len() + 18, "{kind:?}");
        for v in ["$12,000", "$38,000", "$9,000", "$27,000"] {
            assert_eq!(count(&on, v), count(&off, v) + 1, "{kind:?}: {v}");
        }
        // Stacked areas label the source values, not cumulative totals (12,000 + 38,000).
        assert_eq!(count(&on, "$50,000"), count(&off, "$50,000"), "{kind:?}: cumulative total shown");
        let polys = |p: &[Prim]| p.iter().filter(|p| matches!(p, Prim::Polygon { .. })).cloned().collect::<Vec<_>>();
        assert_eq!(polys(&on), polys(&off));
        // The first series' labels are drawn after every area, so the next area can't cover them.
        let last_poly = on.iter().rposition(|p| matches!(p, Prim::Polygon { .. }));
        let first_label = on.iter().position(|p| matches!(p, Prim::Text { text, .. } if text == "$12,000"));
        assert!(first_label > last_poly, "{kind:?}: label drawn under a later area");
    }
}

#[test]
fn a_multi_level_category_block_draws_its_innermost_level() {
    // A PivotChart's two levels of row labels in A1:B4, the outer one (country) on the left:
    // one label per point, from the innermost column.
    let mut wb = Workbook::new();
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "Graph".into();
        for (r, (outer, inner)) in [("Canada", "Ottawa"), ("", "Toronto"), ("USA", "Boston"), ("", "NYC")].iter().enumerate() {
            if !outer.is_empty() {
                s.set_value(CellRef::new(r as u32, 0), Value::from(*outer));
            }
            s.set_value(CellRef::new(r as u32, 1), Value::from(*inner));
            s.set_value(CellRef::new(r as u32, 2), Value::Number(r as f64 + 1.0));
            s.set_value(CellRef::new(5, r as u32), Value::from(*inner));
            s.set_value(CellRef::new(6, r as u32), Value::from(*outer));
        }
    }
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![Series {
        categories: Some("Graph!$A$1:$B$4".into()),
        values: "Graph!$C$1:$C$4".into(),
        innermost_categories: true,
        ..Series::default()
    }];
    let data = resolve(&wb, 0, &c);
    assert_eq!(data.categories, vec!["Ottawa", "Toronto", "Boston", "NYC"]);
    assert!(data.category_levels.is_empty(), "innermost PivotChart must not expose outer labels");
    // A block with a column per point: its last row is the innermost level.
    c.series[0].categories = Some("Graph!$A$6:$D$7".into());
    let data = resolve(&wb, 0, &c);
    assert_eq!(data.categories, vec!["Canada", "", "USA", ""]);
    assert!(data.category_levels.is_empty(), "innermost PivotChart must not expose outer labels");
    // Without the flag, every cell is a label, as for any other chart.
    c.series[0].categories = Some("Graph!$A$1:$B$4".into());
    c.series[0].innermost_categories = false;
    let data = resolve(&wb, 0, &c);
    assert_eq!(data.categories, vec!["Ottawa", "Toronto", "Boston", "NYC"]);
    assert_eq!(data.category_levels, vec![vec!["Canada", "", "USA", ""]]);
}

#[test]
fn drawing_and_resolving_agree_on_the_combo_plot_kind() {
    // Resolved series carry `Chart::series_kind`, the kind drawing uses: for every chart kind,
    // series kind (or none) and series index it is never a combo, and outside a combo it is the
    // chart's kind or one of its family.
    let wb = Workbook::new();
    let series_kinds = std::iter::once(None).chain(ALL_KINDS.iter().map(|k| Some(*k)));
    for ck in ALL_KINDS {
        for sk in series_kinds.clone() {
            for i in 0..3 {
                let mut c = chart(ck);
                c.series = (0..3).map(|j| Series { kind: if j == i { sk } else { None }, ..Default::default() }).collect();
                let resolved: Vec<ChartKind> = resolve(&wb, 0, &c).series.iter().map(|s| s.kind).collect();
                assert_eq!(resolved, c.series_kinds(), "{ck:?} {sk:?} {i}");
                if ck != ChartKind::Combo {
                    assert!(gridcraft_model::same_family(ck, resolved[i]), "{ck:?} {sk:?} {i}");
                } else {
                    assert_ne!(resolved[i], ChartKind::Combo);
                }
            }
        }
    }
}

#[test]
fn ticks_of_a_scale_off_the_step_grid_start_at_its_min() {
    let s = Scale { min: 3.0, max: 7.0, step: 4.0, logarithmic: false, reversed: false };
    assert_eq!(s.ticks(), vec![3.0, 7.0]);
    // Aligned scales still snap float error away.
    let s = Scale { min: 0.0, max: 1.0, step: 0.1, logarithmic: false, reversed: false };
    assert!((s.ticks()[3] - 0.3).abs() < 1e-12 && s.ticks()[0] == 0.0);
}

#[test]
fn hundred_percent_stacked_areas_fill_each_category_to_its_total() {
    let d = ChartData {
        category_levels: vec![],
        palette: vec![],
        categories: ["Q1", "Q2", "Q3", "Q4"].iter().map(|s| s.to_string()).collect(),
        series: vec![
            series("North", &[10.0, 30.0, 0.0, 5.0], [20, 96, 130, 255], ChartKind::AreaStacked100),
            series("South", &[30.0, 10.0, 0.0, 15.0], [25, 107, 36, 255], ChartKind::AreaStacked100),
        ],
    };
    let mut c = chart(ChartKind::AreaStacked100);
    c.data_labels = false;
    let p = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let t = texts(&p);
    assert!(t.contains(&"100%") && t.contains(&"0%"), "{t:?}");
    assert!(!t.contains(&"40"), "{t:?}");
    let polys: Vec<&Vec<[f32; 2]>> = p
        .iter()
        .filter_map(|p| match p {
            Prim::Polygon { pts, .. } => Some(pts),
            _ => None,
        })
        .collect();
    let (Some(north), Some(south)) = (polys.first(), polys.get(1)) else { panic!("two areas expected: {polys:?}") };
    // Each polygon is its top edge left to right, then its base right to left.
    let top = |poly: &[[f32; 2]], j: usize| poly.get(j).map(|p| p[1]).unwrap_or(f32::NAN);
    let base = |poly: &[[f32; 2]], j: usize| poly.get(poly.len() - 1 - j).map(|p| p[1]).unwrap_or(f32::NAN);
    let (y0, y100) = (base(north, 0), top(south, 0));
    assert!(y0 > y100, "{y0} {y100}");
    let frac = |y: f32| (y0 - y) / (y0 - y100);
    for (j, share) in [(0, 0.25), (1, 0.75), (3, 0.25)] {
        assert!((frac(top(north, j)) - share).abs() < 1e-3, "Q{}: North reaches {}", j + 1, frac(top(north, j)));
        assert!((frac(top(south, j)) - 1.0).abs() < 1e-3, "Q{}: South reaches {}", j + 1, frac(top(south, j)));
    }
    // A category whose total is zero stays on the baseline.
    assert!(frac(top(south, 2)).abs() < 1e-3, "Q3: South reaches {}", frac(top(south, 2)));
}

#[test]
fn hundred_percent_stacked_lines_end_each_category_at_its_total() {
    let (north_color, south_color) = ([20, 96, 130, 255], [25, 107, 36, 255]);
    for kind in [ChartKind::LineStacked100, ChartKind::LineStacked100Markers] {
        let d = ChartData {
            category_levels: vec![],
            palette: vec![],
            categories: ["Q1", "Q2", "Q3", "Q4"].iter().map(|s| s.to_string()).collect(),
            series: vec![series("North", &[10.0, 30.0, 0.0, 5.0], north_color, kind), series("South", &[30.0, 10.0, 0.0, 15.0], south_color, kind)],
        };
        let mut c = chart(kind);
        c.data_labels = false;
        let p = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
        let t = texts(&p);
        assert!(t.contains(&"100%") && t.contains(&"0%"), "{kind:?}: {t:?}");
        assert!(!t.contains(&"40"), "{kind:?}: {t:?}");
        // The value axis labels sit on their gridlines.
        let label_y = |s: &str| {
            p.iter()
                .find_map(|p| match p {
                    Prim::Text { text, y, .. } if text == s => Some(*y),
                    _ => None,
                })
                .unwrap_or(f32::NAN)
        };
        let (y0, y100) = (label_y("0%"), label_y("100%"));
        assert!(y0 > y100, "{kind:?}: {y0} {y100}");
        let frac = |y: f32| (y0 - y) / (y0 - y100);
        let line = |color: Rgba| {
            p.iter()
                .find_map(|p| match p {
                    // The series line is 2.25 wide; its legend swatch is 2.0.
                    Prim::Line { pts, color: c, width, .. } if *c == color && *width > 2.1 => {
                        Some(pts.iter().map(|q| frac(q[1])).collect::<Vec<f32>>())
                    }
                    _ => None,
                })
                .unwrap_or_default()
        };
        let (north, south) = (line(north_color), line(south_color));
        assert_eq!((north.len(), south.len()), (4, 4), "{kind:?}: {north:?} {south:?}");
        // A category whose total is zero stays on the baseline.
        for (j, (n, s)) in [(0.25, 1.0), (0.75, 1.0), (0.0, 0.0), (0.25, 1.0)].into_iter().enumerate() {
            assert!((north[j] - n).abs() < 1e-3 && (south[j] - s).abs() < 1e-3, "{kind:?} Q{}: {} {}", j + 1, north[j], south[j]);
        }
        // Point markers have a white outline; the legend's marker swatches have none.
        let circles = |outlined: bool| {
            p.iter()
                .filter(|p| matches!(p, Prim::Circle { fill: Some(f), stroke, .. } if (*f == north_color || *f == south_color) && stroke.is_some() == outlined))
                .count()
        };
        let with_markers = kind == ChartKind::LineStacked100Markers;
        assert_eq!((circles(true), circles(false)), if with_markers { (8, 2) } else { (0, 0) }, "{kind:?}");
    }
}

#[test]
fn hundred_percent_axis_keeps_fixed_bounds_with_major_unit_override() {
    let kind = ChartKind::LineStacked100;
    let d = ChartData {
        categories: ["Q1", "Q2"].map(String::from).to_vec(),
        series: vec![series("A", &[1.0, 2.0], [20, 96, 130, 255], kind), series("B", &[3.0, 4.0], [25, 107, 36, 255], kind)],
        ..Default::default()
    };
    let mut c = chart(kind);
    c.format.y_axis.major_unit = Some(0.3);
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    let labels = texts(&prims);
    assert!(labels.contains(&"0%"), "{labels:?}");
    let maximum_percent_tick = labels.iter().filter_map(|label| label.strip_suffix('%')?.parse::<u32>().ok()).max().unwrap_or_default();
    assert!(maximum_percent_tick <= 100, "a unit override must not expand a 100% axis: {labels:?}");
}

#[test]
fn hundred_percent_log_axis_uses_smallest_positive_stacked_share() {
    let kind = ChartKind::LineStacked100;
    let small_share = [20, 96, 130, 255];
    let d = ChartData {
        categories: ["Q1", "Q2"].map(String::from).to_vec(),
        series: vec![series("Small", &[1.0, 2.0], small_share, kind), series("Rest", &[999_999.0, 1_999_998.0], [25, 107, 36, 255], kind)],
        ..Default::default()
    };
    let mut c = chart(kind);
    c.format.y_axis.logarithmic = true;
    let prims = render(&c, &d, 640.0, 400.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Line { pts, color, width, .. } if *color == small_share && *width > 2.1 && pts.len() >= 2)),
        "the 1-in-1,000,000 share must remain visible on a logarithmic axis"
    );
}

#[test]
fn two_level_categories_resolve_and_draw() {
    let years = ["2023", "", "", "2024", "", ""];
    let months = ["Oct", "Nov", "Dec", "Jan", "Feb", "Mar"];
    let mut wb = Workbook::new();
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "Sales".into();
        for (i, (y, m)) in years.iter().zip(months).enumerate() {
            // Year beside month beside the values, points down the rows…
            let r = i as u32 + 1;
            if !y.is_empty() {
                s.set_value(CellRef::new(r, 0), Value::from(*y));
                s.set_value(CellRef::new(10, i as u32), Value::from(*y));
            }
            s.set_value(CellRef::new(r, 1), Value::from(m));
            s.set_value(CellRef::new(r, 2), Value::Number(10.0 * (i as f64 + 1.0)));
            // …and the same table in rows, points along the columns.
            s.set_value(CellRef::new(11, i as u32), Value::from(m));
            s.set_value(CellRef::new(12, i as u32), Value::Number(10.0 * (i as f64 + 1.0)));
        }
    }
    let mut c = chart(ChartKind::Line);
    c.series = vec![Series { categories: Some("Sales!$A$2:$B$7".into()), values: "Sales!$C$2:$C$7".into(), ..Default::default() }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.categories, months);
    assert_eq!(d.category_levels, vec![years.map(String::from).to_vec()]);

    let texts = |prims: &[Prim]| -> Vec<(String, f32, f32)> {
        prims.iter().filter_map(|p| if let Prim::Text { text, x, y, .. } = p { Some((text.clone(), *x, *y)) } else { None }).collect()
    };
    let prims = render(&c, &d, 600.0, 300.0, &ApproxMeasure);
    assert_sane(&prims, 600.0, 300.0);
    let t = texts(&prims);
    let at = |t: &[(String, f32, f32)], s: &str| {
        t.iter().find(|(x, _, _)| x == s).map(|(_, x, y)| (*x, *y)).unwrap_or_else(|| panic!("no {s:?} in {t:?}"))
    };
    // Six evenly spaced month labels across the plot, not twelve slots for a two-column range.
    let xs: Vec<f32> = months.iter().map(|m| at(&t, m).0).collect();
    let step = xs[1] - xs[0];
    assert!(step > 40.0 && xs.windows(2).all(|w| (w[1] - w[0] - step).abs() < 0.5), "{xs:?}");
    // The years sit in a row below the months, each under its own group.
    let (x23, y23) = at(&t, "2023");
    let (x24, y24) = at(&t, "2024");
    assert!(y23 > at(&t, "Oct").1 && (y23 - y24).abs() < 0.01, "{t:?}");
    assert!(x23 < at(&t, "Dec").0 && x24 > at(&t, "Dec").0 && x24 < at(&t, "Mar").0, "{t:?}");

    // Bars: the levels stand in a column left of the labels.
    c.kind = ChartKind::BarClustered;
    let prims = render(&c, &d, 600.0, 300.0, &ApproxMeasure);
    assert_sane(&prims, 600.0, 300.0);
    let t = texts(&prims);
    let (x23, y23) = at(&t, "2023");
    let (x_oct, y_oct) = at(&t, "Oct");
    // Categories run up the axis: the group's name sits left of its labels, between Oct and Dec.
    assert!(x23 < x_oct && y23 < y_oct && y23 > at(&t, "Dec").1, "{t:?}");
    let (x24, y24) = at(&t, "2024");
    assert!((x23 - x24).abs() < 0.01 && y24 < y23, "same column, 2024 above: {t:?}");

    // A row of values: the levels are rows.
    c.series[0].categories = Some("Sales!$A$11:$F$12".into());
    c.series[0].values = "Sales!$A$13:$F$13".into();
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.categories, months);
    assert_eq!(d.category_levels, vec![years.map(String::from).to_vec()]);

    // One column of categories: a plain axis, as before.
    c.series[0].categories = Some("Sales!$B$2:$B$7".into());
    c.series[0].values = "Sales!$C$2:$C$7".into();
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.categories, months);
    assert!(d.category_levels.is_empty());
}

#[test]
fn square_category_blocks_keep_their_declared_orientation_on_ties() {
    let mut wb = Workbook::new();
    let s = wb.sheet_mut(0).unwrap();
    s.name = "Data".into();
    for (i, value) in ["A1", "B1", "A2", "B2", "A3", "B3"].iter().enumerate() {
        s.set_value(CellRef::parse(value).unwrap(), Value::from(*value));
        s.set_value(CellRef::new(3, i as u32), Value::Number(i as f64 + 1.0));
    }
    let mut c = chart(ChartKind::Line);
    c.series = vec![Series { categories: Some("Data!$A$1:$B$2".into()), values: "Data!$A$3:$B$3".into(), ..Series::default() }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.categories, vec!["A2", "B2"]);
    assert_eq!(d.category_levels, vec![vec!["A1", "B1"]]);
}

#[test]
fn multilevel_categories_follow_axis_reversal_and_inherit_axis_fonts() {
    let d = ChartData {
        categories: ["Oct", "Nov", "Dec", "Jan", "Feb", "Mar"].map(String::from).to_vec(),
        category_levels: vec![["2023", "", "", "2024", "", ""].map(String::from).to_vec()],
        series: vec![series("Sales", &[1., 2., 3., 4., 5., 6.], [12, 34, 56, 255], ChartKind::Line)],
        ..Default::default()
    };
    for (kind, role) in [(ChartKind::Line, "x_axis"), (ChartKind::BarClustered, "y_axis")] {
        let mut c = chart(kind);
        let style = gridcraft_model::ChartTextFormat {
            name: Some("DejaVu Sans".into()),
            size: Some(12.0),
            italic: Some(true),
            color: Some([128, 32, 64, 255]),
            ..Default::default()
        };
        c.format.text.insert(role.into(), style.clone());
        c.format.text.insert("data_labels".into(), gridcraft_model::ChartTextFormat { size: Some(7.0), ..Default::default() });
        for reversed in [false, true] {
            if role == "x_axis" {
                c.format.x_axis.reversed = reversed;
            } else {
                c.format.y_axis.reversed = reversed;
            }
            let prims = render(&c, &d, 640., 400., &ApproxMeasure);
            assert_sane(&prims, 640., 400.);
            let at = |label: &str| {
                prims
                    .iter()
                    .find_map(|p| match p {
                        Prim::Text { x, y, text, role: actual, format, size, color, .. } if text == label => {
                            assert_eq!(actual, role);
                            assert_eq!(**format, style);
                            assert_eq!(*size, 12.0);
                            assert_eq!(*color, [128, 32, 64, 255]);
                            Some(if role == "x_axis" { *x } else { *y })
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            let (year, first, last) = (at("2023"), at("Oct"), at("Dec"));
            assert!(year > first.min(last) && year < first.max(last));
            assert_eq!(at("2023") < at("2024"), (role == "x_axis") != reversed);
        }
    }
}

#[test]
fn a_huge_trendline_forecast_does_not_collapse_the_columns() {
    let m = ApproxMeasure;
    let tc: Rgba = [1, 2, 3, 255];
    let col: Rgba = [10, 20, 30, 255];
    let mut s = series("Sales", &[1.0, 3.0, 2.0, 5.0, 4.0], col, ChartKind::ColumnClustered);
    s.trendlines = vec![TrendlineData { spec: Trendline { forward: 1e6, backward: 1e6, ..Trendline::default() }, color: tc }];
    let d = ChartData { palette: vec![], category_levels: vec![], categories: ["a", "b", "c", "d", "e"].map(String::from).to_vec(), series: vec![s] };
    let mut c = chart(ChartKind::ColumnClustered);
    c.legend = LegendPos::None;
    let prims = render(&c, &d, 600.0, 400.0, &m);
    assert_sane(&prims, 600.0, 400.0);
    let widths: Vec<f32> =
        prims.iter().filter_map(|p| if let Prim::Rect { w, fill: Some(f), .. } = p { (*f == col).then_some(*w) } else { None }).collect();
    assert_eq!(widths.len(), 5);
    assert!(widths.iter().all(|w| *w > 4.0), "columns stay visible: {widths:?}");
    let trend = lines_of(&prims, tc);
    assert_eq!(trend.len(), 1);
    assert!(trend[0].len() >= 20, "the trendline is sampled over the plot, not the forecast: {}", trend[0].len());
}

#[test]
fn box_whisker_draws_each_series_quartile_method() {
    use gridcraft_model::QuartileMethod;
    let mut c = chart(ChartKind::BoxWhisker);
    c.legend = LegendPos::None;
    c.series = vec![Series::default(), Series { quartiles: QuartileMethod::Inclusive, ..Default::default() }];
    let color = [12, 34, 56, 255];
    let d = ChartData {
        series: vec![series("A", &[1., 2., 3., 4., 5., 6.], color, c.kind), series("B", &[1., 2., 3., 4., 5., 6.], color, c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &d, 640., 400., &ApproxMeasure);
    let heights: Vec<f32> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { h, fill, .. } if *fill == Some(color) => Some(*h),
            _ => None,
        })
        .collect();
    assert_eq!(heights.len(), 2);
    // The boxes span 3.5 and 2.5 data units on the same value axis.
    assert!((heights[0] / heights[1] - 1.4).abs() < 0.001);
}

/// Defined-name series titles on sheets with apostrophes resolve properly.
#[test]
fn a_series_named_by_a_name_on_a_sheet_with_an_apostrophe_resolves() {
    // #2012: `'Bob''s'!Title` kept the doubled quote, so the sheet wasn't found and the series
    // was named by the literal text.
    let mut wb = Workbook::new();
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "Bob's".into();
        s.set_value(CellRef::new(0, 0), Value::from("Takings"));
        s.set_value(CellRef::new(1, 0), Value::Number(4.0));
        s.set_value(CellRef::new(2, 0), Value::Number(9.0));
    }
    wb.names.push(gridcraft_model::DefinedName {
        name: "Title".into(),
        scope: Some(0),
        formula: "'Bob''s'!$A$1".into(),
        comment: String::new(),
        hidden: false,
    });
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![Series {
        name: Some("'Bob''s'!Title".into()),
        categories: None,
        values: "'Bob''s'!$A$2:$A$3".into(),
        bubble_sizes: None,
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        ..Series::default()
    }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series.first().map(|s| s.name.as_str()), Some("Takings"));
}

/// Defined-name series titles on sheets whose names contain `!` resolve properly.
#[test]
fn a_series_named_by_a_name_on_a_sheet_with_a_bang_resolves() {
    // `'a!b'!Title`: the sheet name holds a `!`, so the evaluator must split the parsed name at
    // the last one, not the first.
    let mut wb = Workbook::new();
    {
        let s = wb.sheet_mut(0).unwrap();
        s.name = "a!b".into();
        s.set_value(CellRef::new(0, 0), Value::from("Takings"));
        s.set_value(CellRef::new(1, 0), Value::Number(4.0));
        s.set_value(CellRef::new(2, 0), Value::Number(9.0));
    }
    wb.names.push(gridcraft_model::DefinedName {
        name: "Title".into(),
        scope: Some(0),
        formula: "'a!b'!$A$1".into(),
        comment: String::new(),
        hidden: false,
    });
    let mut c = chart(ChartKind::ColumnClustered);
    c.series = vec![Series {
        name: Some("'a!b'!Title".into()),
        categories: None,
        values: "'a!b'!$A$2:$A$3".into(),
        bubble_sizes: None,
        color: None,
        secondary: false,
        kind: None,
        quartiles: Default::default(),
        smooth: false,
        trendlines: Vec::new(),
        ..Series::default()
    }];
    let d = resolve(&wb, 0, &c);
    assert_eq!(d.series.first().map(|s| s.name.as_str()), Some("Takings"));
}

/// Volatile functions in series values or names mark the chart as volatile.
#[test]
fn volatile_series_formulas_are_detected() {
    let wb = Workbook::new();
    let with = |values: &str, name: Option<&str>| {
        let mut c = chart(ChartKind::Line);
        c.series.push(Series {
            name: name.map(Into::into),
            categories: None,
            values: values.into(),
            bubble_sizes: None,
            color: None,
            secondary: false,
            kind: None,
            smooth: false,
            quartiles: Default::default(),
            trendlines: vec![],
            innermost_categories: false,
            number_format: None,
        });
        c
    };
    assert!(has_volatile_series(&wb, 0, &with("=NOW()", None)));
    assert!(has_volatile_series(&wb, 0, &with("=SUM(A1:A3)*rand ()", None)));
    assert!(has_volatile_series(&wb, 0, &with("Sheet1!$B$2:$B$9", Some("=TODAY()"))));
    assert!(has_volatile_series(&wb, 0, &with("=RANDARRAY(5)", None)));
    assert!(has_volatile_series(&wb, 0, &with("=_xlfn.RANDARRAY(5)", None)));
    assert!(!has_volatile_series(&wb, 0, &with("Sheet1!$B$2:$B$9", Some("Sheet1!$B$1"))));
    assert!(!has_volatile_series(&wb, 0, &with("=MYRAND(A1)", None)));
    assert!(!has_volatile_series(&wb, 0, &with("=Sheet1!$NOW", None)));
    assert!(!has_volatile_series(&wb, 0, &chart(ChartKind::Line)));
}

/// Defined names referenced by series formulas are followed for volatility checks.
#[test]
fn volatile_defined_names_are_followed() {
    let with = |values: &str| {
        let mut c = chart(ChartKind::Line);
        c.series.push(Series {
            name: None,
            categories: None,
            values: values.into(),
            bubble_sizes: None,
            color: None,
            secondary: false,
            kind: None,
            smooth: false,
            quartiles: Default::default(),
            trendlines: vec![],
            innermost_categories: false,
            number_format: None,
        });
        c
    };
    let name = |name: &str, scope: Option<usize>, formula: &str| gridcraft_model::DefinedName {
        name: name.into(),
        scope,
        formula: formula.into(),
        comment: String::new(),
        hidden: false,
    };
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().name = "Bob's".into();
    wb.names.push(name("FreshClock", None, "NOW()"));
    wb.names.push(name("Later", None, "FreshClock+1"));
    wb.names.push(name("Dice", Some(0), "RANDBETWEEN(1,6)"));
    wb.names.push(name("Rates", None, "'Bob''s'!$A$1:$A$3"));
    wb.names.push(name("Loop", None, "Loop+1"));
    wb.names.push(name("Spin", None, "Spin+NOW()"));
    wb.names.push(name("Roll", None, "LAMBDA(n,n*RAND())"));
    // A workbook-scoped name, a name used inside another, and a sheet-scoped one, bare or qualified.
    assert!(has_volatile_series(&wb, 0, &with("=FreshClock")));
    assert!(has_volatile_series(&wb, 0, &with("=SUM(Later, 1)")));
    assert!(has_volatile_series(&wb, 0, &with("=Dice*2")));
    assert!(has_volatile_series(&wb, 0, &with("='Bob''s'!Dice")));
    assert!(has_volatile_series(&wb, 0, &with("=Roll(3)")));
    // A self-referencing name ends (it evaluates to an error, not a changing value); one that
    // also calls NOW is volatile.
    assert!(!has_volatile_series(&wb, 0, &with("=Loop")));
    assert!(has_volatile_series(&wb, 0, &with("=Spin")));
    // Many series over the same stable name stay cacheable: each name is followed once.
    let mut many = with("=Rates");
    let first = many.series[0].clone();
    many.series.extend(std::iter::repeat_n(first, 100));
    assert!(!has_volatile_series(&wb, 0, &many));
    // Names nested deeper than the limit are not known to be stable.
    for i in 0..10 {
        wb.names.push(name(&format!("Deep{i}"), None, &format!("Deep{}", i + 1)));
    }
    assert!(has_volatile_series(&wb, 0, &with("=Deep0")));
    // A name that refers to cells, a name inside a string and a name of another scope are stable.
    assert!(!has_volatile_series(&wb, 0, &with("=Rates")));
    assert!(!has_volatile_series(&wb, 0, &with("=\"FreshClock\"")));
    // Dice belongs to sheet 0: seen from another sheet it isn't defined.
    wb.sheets.push(Arc::new(gridcraft_model::Sheet::new("Other")));
    assert!(!has_volatile_series(&wb, 1, &with("=Dice")));
    assert!(has_volatile_series(&wb, 1, &with("=FreshClock")));
}

/// Explicit Excel chart styles should affect default series colours,
/// without changing the workbook theme.
#[test]
fn explicit_chart_styles_use_distinct_default_colors() {
    let wb = Workbook::default();

    let mut c = chart(ChartKind::ColumnClustered);
    c.series.push(Series { values: "{10,20,30}".into(), ..Series::default() });

    c.style = 2;
    let style2 = resolve(&wb, 0, &c).series[0].color;
    assert_eq!(style2, series_color(&wb.theme, 0));

    c.style = 1;
    let style1 = resolve(&wb, 0, &c).series[0].color;

    c.style = 9;
    let style9 = resolve(&wb, 0, &c).series[0].color;

    assert_ne!(style1, style2, "style 1 should differ from style 2");
    assert_ne!(style9, style2, "style 9 should differ from style 2");
}

/// Excel chart styles must not override explicitly assigned series colours.
#[test]
fn explicit_chart_styles_preserve_custom_series_colors() {
    let wb = Workbook::default();
    let mut c = chart(ChartKind::ColumnClustered);

    c.series.push(Series { values: "{10,20,30}".into(), color: Some(Color::rgb(12, 34, 56)), ..Series::default() });

    for style in [1, 2, 9] {
        c.style = style;
        let data = resolve(&wb, 0, &c);

        assert_eq!(data.series[0].color, [12, 34, 56, 255], "explicit series colour changed under chart style {style}");
    }
}

/// Check the first four point colours measured in Excel for styles 1 and 9.
#[test]
fn excel_chart_styles_use_measured_point_palette() {
    let wb = Workbook::default();
    let mut c = chart(ChartKind::Pie);

    c.series.push(Series { values: "{10,20,30,40}".into(), ..Series::default() });

    let expected = [[0x61, 0x61, 0x61, 0xFF], [0xB3, 0xB3, 0xB3, 0xFF], [0x81, 0x81, 0x81, 0xFF], [0x50, 0x50, 0x50, 0xFF]];

    for style in [1, 9] {
        c.style = style;
        let data = resolve(&wb, 0, &c);

        assert_eq!(&data.palette[..4], &expected);
        assert_eq!(data.series[0].color, expected[0]);
    }
}

/// Excel's default-theme chart colours depend on the total series count.
#[test]
fn excel_chart_styles_depend_on_series_count() {
    let wb = Workbook::default();

    let base_series = Series { values: "{10,20,30,40}".into(), ..Series::default() };

    let cases: &[(usize, [[u8; 4]; 3])] = &[
        (6, [[0x55, 0x55, 0x55, 0xFF], [0x9E, 0x9E, 0x9E, 0xFF], [0x72, 0x72, 0x72, 0xFF]]),
        (12, [[0x4F, 0x4F, 0x4F, 0xFF], [0x93, 0x93, 0x93, 0xFF], [0x6A, 0x6A, 0x6A, 0xFF]]),
    ];

    for (count, expected) in cases {
        for style in [1, 9] {
            let mut c = chart(ChartKind::ColumnClustered);
            c.style = style;
            c.series = vec![base_series.clone(); *count];

            let data = resolve(&wb, 0, &c);

            assert_eq!(data.series.len(), *count);

            for (i, color) in expected.iter().enumerate() {
                assert_eq!(data.series[i].color, *color, "style {style}, {count} series, index {i}");
            }
        }
    }
}

/// Style 9 uses white outlines on column and bar data rectangles.
#[test]
fn explicit_style_nine_draws_white_column_outlines() {
    let wb = Workbook::default();

    for kind in [
        ChartKind::ColumnClustered,
        ChartKind::BarClustered,
        ChartKind::ColumnStacked,
        ChartKind::BarStacked,
        ChartKind::ColumnStacked100,
        ChartKind::BarStacked100,
    ] {
        let mut c = chart(kind);
        c.legend = LegendPos::None;
        c.series.push(Series { values: "{10,20,30,40}".into(), ..Series::default() });

        for style in [1, 2, 9] {
            c.style = style;
            let data = resolve(&wb, 0, &c);
            let color = data.series[0].color;
            let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);

            let outlines: Vec<_> = prims
                .iter()
                .filter_map(|p| match p {
                    Prim::Rect { fill: Some(fill), stroke, .. } if *fill == color => Some(*stroke),
                    _ => None,
                })
                .collect();

            assert!(!outlines.is_empty(), "No data rectangles for {kind:?}, style {style}");

            let expected = if style == 9 { Some(([255, 255, 255, 255], 1.0)) } else { None };

            assert!(outlines.iter().all(|stroke| *stroke == expected), "Unexpected outline for {kind:?}, style {style}: {outlines:?}");
        }
    }
}

/// Excel's default line weights are 3 pt for style 1 and 5 pt for style 9.
/// Other styles retain GridCraft's existing stroke width.
#[test]
fn explicit_excel_styles_set_line_stroke_width() {
    let color: Rgba = [17, 73, 131, 255];

    for kind in [ChartKind::Line, ChartKind::LineMarkers, ChartKind::LineStacked] {
        let data = ChartData {
            categories: ["Jan", "Feb", "Mar", "Apr"].map(String::from).to_vec(),
            category_levels: vec![],
            palette: vec![],
            series: vec![series("North", &[12.0, 19.0, 25.0, 30.0], color, kind)],
        };

        let mut c = chart(kind);
        c.legend = LegendPos::None;
        c.data_labels = false;

        for (style, expected_width) in [(0, 2.25_f32), (1, 3.0), (2, 2.25), (9, 5.0), (48, 2.25)] {
            c.style = style;

            let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);

            let widths: Vec<f32> = prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Line { color: line_color, width, .. } if *line_color == color => Some(*width),
                    _ => None,
                })
                .collect();

            assert_eq!(widths, vec![expected_width], "Unexpected stroke width for {kind:?}, style {style}");
        }
    }
}

/// Narrow style 9 bars (at or below the 1 px outline width) omit the white stroke so their gray fill stays visible.
#[test]
fn narrow_style_9_bars_retain_visible_fill() {
    let fill_color: Rgba = [0x61, 0x61, 0x61, 0xFF];
    // Stay within MAX_LABELS (200) so data labels remain active on the direct unmerged path,
    // while keeping each single-series slot <= 0.88 px inside the 220 px chart.
    let count = 100usize;
    let categories: Vec<String> = (0..count).map(|i| format!("C{i}")).collect();
    let values = vec![50.0; count];

    for kind in [ChartKind::ColumnClustered, ChartKind::BarClustered] {
        let data = ChartData {
            categories: categories.clone(),
            category_levels: vec![],
            palette: vec![],
            series: vec![series("S1", &values, fill_color, kind)],
        };
        let mut c = chart(kind);
        c.legend = LegendPos::None;
        // Data labels keep bars on the unmerged direct path even when narrower than 1 px.
        c.data_labels = true;
        c.gridlines = false;
        c.style = 9;

        let prims = render(&c, &data, 220.0, 220.0, &ApproxMeasure);
        let narrow_bars: Vec<_> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { w, h, fill: Some(fill), stroke, .. } if *fill == fill_color && (*w <= 1.0 || *h <= 1.0) => Some(*stroke),
                _ => None,
            })
            .collect();

        assert_eq!(narrow_bars.len(), count, "Direct unmerged path must emit all {count} bars individually for {kind:?}");
        assert!(narrow_bars.iter().all(Option::is_none), "Narrow style 9 bars must omit the 1 px white outline: {narrow_bars:?}");
    }
}

// ---------------------------------------------------------------- gradient fills

/// Interpolated pure red→blue band colour (no green, red+blue ≈ 255).
fn is_red_blue_band(color: Rgba) -> bool {
    color[1] == 0 && color[3] == 255 && (i32::from(color[0]) + i32::from(color[2]) - 255).abs() <= 2
}

fn red_blue(angle: f32) -> gridcraft_model::ChartGradient {
    let mut gradient = gridcraft_model::ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
    gradient.angle = Some(angle);
    gradient
}

fn gradient_bands(prims: &[Prim]) -> Vec<Rgba> {
    prims
        .iter()
        .filter_map(|p| match p {
            Prim::Rect { fill: Some(fill), .. } if is_red_blue_band(*fill) => Some(*fill),
            Prim::Polygon { fill, .. } if is_red_blue_band(*fill) => Some(*fill),
            _ => None,
        })
        .collect()
}

#[test]
fn plot_area_gradient_draws_interpolated_bands_over_the_solid_fill() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let solid = [9, 9, 9, 255];
    c.format.plot_area.fill = Some(solid);
    c.format.plot_area.gradient = Some(red_blue(90.0));
    let prims = render(&c, &sample(c.kind), 480.0, 320.0, &ApproxMeasure);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == solid)), "the solid fill is replaced");
    let bands = gradient_bands(&prims);
    assert!(bands.len() >= 24, "{} bands", bands.len());
    let distinct: std::collections::BTreeSet<Rgba> = bands.iter().copied().collect();
    assert!(distinct.len() > 10, "{} distinct colours", distinct.len());
}

#[test]
fn series_bar_gradient_paints_every_bar() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let series_color = [20, 96, 130, 255];
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(0.0)), ..Default::default() });
    let data = ChartData {
        categories: ["A", "B", "C", "D"].map(String::from).to_vec(),
        series: vec![series("S", &[10.0, 20.0, 30.0, 40.0], series_color, c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == series_color)), "bars use bands");
    let bands = gradient_bands(&prims);
    assert!(bands.len() >= 24 * 4, "{} band primitives for four bars", bands.len());
    assert!(bands.iter().any(|f| f[0] > 240) && bands.iter().any(|f| f[2] > 240));
}

#[test]
fn area_gradient_clips_bands_to_the_strip() {
    let mut c = chart(ChartKind::Area);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let series_color = [20, 96, 130, 255];
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(90.0)), ..Default::default() });
    let data = ChartData {
        categories: ["A", "B", "C", "D"].map(String::from).to_vec(),
        series: vec![series("S", &[10.0, 20.0, 30.0, 40.0], series_color, c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Polygon { fill, .. } if *fill == series_color)), "the area uses bands");
    let bands = gradient_bands(&prims);
    assert!(bands.len() >= 24, "{} band fragments", bands.len());
    assert!(prims.iter().all(|p| match p {
        Prim::Polygon { pts, .. } => pts.iter().all(|q| q[0].is_finite() && q[1].is_finite()),
        _ => true,
    }));
}

/// A peak between two sampled points must survive the strip simplification: the banded envelope
/// reaches the same top as the solid polygon does.
#[test]
fn area_gradient_bands_keep_a_peak_between_sampled_points() {
    let mut c = chart(ChartKind::Area);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let series_color = [20, 96, 130, 255];
    let mut values = vec![10.0f64; 193];
    values[95] = 100.0;
    let data = ChartData {
        categories: (0..193).map(|i| format!("C{i}")).collect(),
        series: vec![series("S", &values, series_color, c.kind)],
        ..Default::default()
    };
    let top_of = |prims: &[Prim]| {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Polygon { pts, .. } => pts.iter().map(|q| q[1]).reduce(f32::min),
                _ => None,
            })
            .fold(f32::INFINITY, f32::min)
    };
    let solid_peak = top_of(&render(&c, &data, 800.0, 300.0, &ApproxMeasure));
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(90.0)), ..Default::default() });
    let band_peak = top_of(&render(&c, &data, 800.0, 300.0, &ApproxMeasure));
    assert!(solid_peak.is_finite() && band_peak.is_finite(), "both paths drew the strip");
    assert!(band_peak <= solid_peak + 1.0, "the bands keep the peak: {band_peak} vs {solid_peak}");
}

#[test]
fn unrenderable_gradients_leave_the_drawing_identical() {
    let mut base = chart(ChartKind::ColumnClustered);
    base.title = None;
    base.legend = LegendPos::None;
    base.x_title = None;
    base.y_title = None;
    base.data_labels = false;
    let data = sample(base.kind);
    let baseline = render(&base, &data, 400.0, 300.0, &ApproxMeasure);

    // An empty gradient (no stops) is not renderable and keeps the solid fill.
    let mut empty = base.clone();
    empty.format.plot_area.gradient = Some(gridcraft_model::ChartGradient::default());
    empty.format.chart_area.gradient = Some(gridcraft_model::ChartGradient::default());
    empty
        .format
        .series
        .insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(gridcraft_model::ChartGradient::default()), ..Default::default() });
    assert_eq!(baseline, render(&empty, &data, 400.0, 300.0, &ApproxMeasure));

    // A radial path has no linear angle; it falls back to the same solid drawing.
    let mut radial = base.clone();
    let mut circle = red_blue(0.0);
    circle.angle = None;
    circle.path = Some(gridcraft_model::ChartGradientPath::Circle);
    radial.format.plot_area.gradient = Some(circle.clone());
    radial.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(circle), ..Default::default() });
    assert_eq!(baseline, render(&radial, &data, 400.0, 300.0, &ApproxMeasure));

    // Text keeps its single-colour primitive: a text gradient changes nothing.
    let mut text = base.clone();
    text.format.text.insert("title".into(), gridcraft_model::ChartTextFormat { gradient: Some(red_blue(90.0)), ..Default::default() });
    assert_eq!(baseline, render(&text, &data, 400.0, 300.0, &ApproxMeasure));
}

/// Interpolated pure green→yellow band colour (green stays 255, blue stays 0 as red rises).
fn is_green_yellow_band(color: Rgba) -> bool {
    color[1] == 255 && color[2] == 0 && color[3] == 255
}

fn green_yellow(angle: f32) -> gridcraft_model::ChartGradient {
    let mut gradient = gridcraft_model::ChartGradient::two_stop([0, 255, 0, 255], [255, 255, 0, 255]);
    gradient.angle = Some(angle);
    gradient
}

fn bands_matching(prims: &[Prim], pred: fn(Rgba) -> bool) -> usize {
    prims
        .iter()
        .filter(|p| match p {
            Prim::Rect { fill: Some(fill), .. } | Prim::Polygon { fill, .. } => pred(*fill),
            _ => false,
        })
        .count()
}

fn plain_column() -> (Chart, ChartData) {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let data = ChartData {
        categories: ["A", "B", "C", "D"].map(String::from).to_vec(),
        series: vec![series("S", &[10.0, 20.0, 30.0, 40.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    (c, data)
}

#[test]
fn bar_point_gradient_bands_its_bar_and_ignores_the_series_fill() {
    let (mut c, data) = plain_column();
    let series_color = [20, 96, 130, 255];
    c.format.point_mut(0, 1).gradient = Some(red_blue(0.0));
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    let bands = gradient_bands(&prims);
    assert!(bands.len() > 10, "{} band primitives for one bar", bands.len());
    let solid = prims.iter().filter(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == series_color)).count();
    assert_eq!(solid, 3, "the other three bars keep the series fill");
}

/// Whether a polygon's cross products keep one sign (a convex outline, allowing collinear points).
fn is_convex_polygon(pts: &[[f32; 2]]) -> bool {
    let n = pts.len();
    let mut sign = 0.0f32;
    for i in 0..n {
        let (a, b, c) = (pts[i], pts[(i + 1) % n], pts[(i + 2) % n]);
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() > 1e-4 {
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return false;
            }
        }
    }
    true
}

#[test]
fn a_pie_gradient_bands_are_convex_pieces() {
    // The screen painter fills a non-convex Prim::Polygon through its area mesh, which assumes
    // paired top/baseline vertices: a concave band piece would cover the wrong area.
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(0.0)), ..Default::default() });
    let data = ChartData {
        categories: ["A".into(), "B".into()].to_vec(),
        series: vec![series("S", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Pie)],
        ..Default::default()
    };
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    let pieces: Vec<&Vec<[f32; 2]>> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Polygon { pts, fill, .. } if is_red_blue_band(*fill) => Some(pts),
            _ => None,
        })
        .collect();
    assert!(pieces.len() > 20, "{} gradient pieces", pieces.len());
    for pts in pieces {
        assert!(pts.len() >= 3, "degenerate piece: {pts:?}");
        assert!(is_convex_polygon(pts), "a gradient piece must be convex for the screen polygon consumer: {pts:?}");
    }
}

#[test]
fn point_solid_fill_wins_over_the_series_gradient() {
    let (mut c, data) = plain_column();
    let point_color = [9, 9, 9, 255];
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(0.0)), ..Default::default() });
    c.format.point_mut(0, 1).fill_color = Some(point_color);
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == point_color)), "the point's solid fill is painted");
    let bands = gradient_bands(&prims);
    assert!(bands.len() >= 24 * 3, "{} band primitives for the three un-overridden bars", bands.len());
    assert!(bands.len() < 24 * 4, "the overridden bar is not banded: {}", bands.len());
}

#[test]
fn point_gradient_wins_over_its_solid_fill_and_the_series_gradient() {
    let (mut c, data) = plain_column();
    let point_solid = [9, 9, 9, 255];
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(green_yellow(0.0)), ..Default::default() });
    c.format.point_mut(0, 1).gradient = Some(red_blue(0.0));
    c.format.point_mut(0, 1).fill_color = Some(point_solid);
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == point_solid)),
        "the point gradient replaces its solid fill"
    );
    assert!(gradient_bands(&prims).len() >= 24, "the point's own gradient is drawn");
    let series_bands = bands_matching(&prims, is_green_yellow_band);
    assert!(series_bands >= 24 * 3, "{series_bands} series-gradient bands for the other bars");
    assert!(series_bands < 24 * 4, "the point bar does not keep the series gradient: {series_bands}");
}

#[test]
fn a_pie_series_gradient_reaches_every_slice() {
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.x_title = None;
        c.y_title = None;
        c.data_labels = false;
        let series_color = [20, 96, 130, 255];
        let data = ChartData {
            categories: ["A".into(), "B".into(), "C".into()].to_vec(),
            series: vec![series("S", &[1.0, 2.0, 3.0], series_color, kind)],
            ..Default::default()
        };
        // The pane's Gradient Fill writes the series gradient, not a point gradient.
        c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(0.0)), ..Default::default() });
        let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
        let bands = gradient_bands(&prims);
        assert!(bands.len() >= 24, "{kind:?}: {} band primitives", bands.len());
        assert!(!prims.iter().any(|p| matches!(p, Prim::Wedge { fill, .. } if *fill == series_color)), "{kind:?}: the solid series fill is replaced");
    }
}

#[test]
fn a_point_solid_fill_outranks_a_pie_series_gradient() {
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let data = ChartData {
        categories: ["A".into(), "B".into()].to_vec(),
        series: vec![series("S", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Pie)],
        ..Default::default()
    };
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { gradient: Some(red_blue(0.0)), ..Default::default() });
    let point_color = [9, 9, 9, 255];
    c.format.point_mut(0, 1).fill_color = Some(point_color);
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Wedge { fill, .. } if *fill == point_color)),
        "the point's solid fill is painted, not the series gradient"
    );
}

#[test]
fn pie_point_gradient_bands_the_slice_with_finite_polygons() {
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let data = ChartData {
        categories: ["A".into(), "B".into()].to_vec(),
        series: vec![series("S", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Pie)],
        ..Default::default()
    };
    c.format.point_mut(0, 1).gradient = Some(red_blue(0.0));
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    let bands = gradient_bands(&prims);
    assert!(bands.len() > 10, "{} wedge band primitives", bands.len());
    assert!(prims.iter().any(|p| matches!(p, Prim::Wedge { .. })), "the un-overridden slice stays a solid wedge");
    assert!(prims.iter().all(|p| match p {
        Prim::Polygon { pts, .. } => pts.len() >= 3 && pts.iter().all(|q| q[0].is_finite() && q[1].is_finite()),
        _ => true,
    }));
}

#[test]
fn unrenderable_point_gradients_leave_the_bars_identical() {
    let (base, data) = plain_column();
    let baseline = render(&base, &data, 400.0, 300.0, &ApproxMeasure);

    let mut empty = base.clone();
    empty.format.point_mut(0, 1).gradient = Some(gridcraft_model::ChartGradient::default());
    assert_eq!(baseline, render(&empty, &data, 400.0, 300.0, &ApproxMeasure));

    let mut radial = base.clone();
    let mut circle = red_blue(0.0);
    circle.angle = None;
    circle.path = Some(gridcraft_model::ChartGradientPath::Circle);
    radial.format.point_mut(0, 1).gradient = Some(circle);
    assert_eq!(baseline, render(&radial, &data, 400.0, 300.0, &ApproxMeasure));
}

// ---------------------------------------------------------------- pattern fills

fn pattern(name: &str) -> gridcraft_model::ChartPattern {
    gridcraft_model::ChartPattern { preset: name.into(), foreground: [10, 20, 30, 255], background: [200, 210, 220, 255] }
}

fn pattern_lines(prims: &[Prim]) -> usize {
    prims.iter().filter(|p| matches!(p, Prim::Line { color, .. } if *color == [10, 20, 30, 255])).count()
}

fn pattern_polygons(prims: &[Prim]) -> usize {
    prims.iter().filter(|p| matches!(p, Prim::Polygon { fill, .. } if *fill == [10, 20, 30, 255])).count()
}

#[test]
fn horz_pattern_draws_more_than_five_line_prims() {
    let (mut c, data) = plain_column();
    c.format.plot_area.pattern = Some(pattern("horz"));
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(pattern_lines(&prims) > 5, "{} horizontal pattern lines", pattern_lines(&prims));
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == [200, 210, 220, 255])),
        "the pattern paints its background"
    );
}

#[test]
fn pct50_dots_are_denser_than_pct5() {
    let (mut dense, data) = plain_column();
    dense.format.plot_area.pattern = Some(pattern("pct50"));
    let dense = pattern_polygons(&render(&dense, &data, 400.0, 300.0, &ApproxMeasure));

    let (mut sparse, _) = plain_column();
    sparse.format.plot_area.pattern = Some(pattern("pct5"));
    let sparse = pattern_polygons(&render(&sparse, &data, 400.0, 300.0, &ApproxMeasure));

    assert!(sparse > 5, "{sparse} pct5 dots");
    assert!(dense > sparse * 2, "pct50 has {dense} dots, pct5 has {sparse}");
}

/// DrawingML defines `pctN` by the share of the surface its foreground paints, not by a sparse
/// lattice of fixed dots.
#[test]
fn pct_presets_cover_the_surface_they_declare() {
    fn shoelace(pts: &[[f32; 2]]) -> f32 {
        (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f32>()
            .abs()
            / 2.0
    }
    let coverage = |preset: &str| {
        let (mut c, data) = plain_column();
        c.format.plot_area.pattern = Some(pattern(preset));
        let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
        let surface = prims
            .iter()
            .find_map(|p| match p {
                Prim::Rect { w, h, fill: Some(fill), .. } if *fill == [200, 210, 220, 255] => Some(*w * *h),
                _ => None,
            })
            .expect("the pattern paints its background");
        let foreground: f32 = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Polygon { pts, fill, .. } if *fill == [10, 20, 30, 255] => Some(shoelace(pts)),
                Prim::Polygon { pts, fill, .. } if *fill == [200, 210, 220, 255] => Some(-shoelace(pts)),
                _ => None,
            })
            .sum();
        foreground / surface
    };
    let (light, mid, dense) = (coverage("pct10"), coverage("pct50"), coverage("pct90"));
    assert!((light - 0.10).abs() < 0.06, "pct10 covers {light}");
    assert!((mid - 0.50).abs() < 0.10, "pct50 covers {mid}");
    assert!((dense - 0.90).abs() < 0.10, "pct90 covers {dense}");
    assert!(light < mid && mid < dense, "coverage rises with the preset: {light}, {mid}, {dense}");
}

/// A pattern whose background equals the series colour must survive the series recolouring pass:
/// the fragments describe the pattern, not the solid fill that `fill_color` replaces.
#[test]
fn an_area_pattern_is_not_recoloured_by_the_series_fill() {
    let mut c = chart(ChartKind::Area);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let series_color = [20, 96, 130, 255];
    let mut fill = pattern("horz");
    fill.background = series_color;
    fill.foreground = [255, 255, 255, 255];
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { pattern: Some(fill), fill_color: Some([255, 0, 0, 255]), ..Default::default() });
    let data = ChartData {
        categories: ["A", "B", "C", "D"].map(String::from).to_vec(),
        series: vec![series("S", &[10.0, 20.0, 30.0, 40.0], series_color, c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Line { color, .. } if *color == [255, 255, 255, 255])), "the pattern lines keep their colour");
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Polygon { fill, .. } if *fill == series_color)),
        "the pattern background keeps the series colour it was painted with"
    );
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Polygon { fill, .. } | Prim::Rect { fill: Some(fill), .. } if *fill == [255, 0, 0, 255])),
        "the pattern wins over the fill colour"
    );
}

#[test]
fn pattern_beats_a_gradient_on_the_same_surface() {
    let (mut c, data) = plain_column();
    c.format.plot_area.pattern = Some(pattern("horz"));
    c.format.plot_area.gradient = Some(red_blue(0.0));
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(gradient_bands(&prims).is_empty(), "the gradient is not banded");
    assert!(pattern_lines(&prims) > 5, "the pattern is drawn instead");
}

#[test]
fn point_pattern_draws_over_its_bar_and_suppresses_the_series_fill() {
    let (mut c, data) = plain_column();
    let series_color = [20, 96, 130, 255];
    c.format.point_mut(0, 1).pattern = Some(pattern("horz"));
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(pattern_lines(&prims) > 5, "{} horizontal pattern lines", pattern_lines(&prims));
    let solid = prims.iter().filter(|p| matches!(p, Prim::Rect { fill: Some(fill), .. } if *fill == series_color)).count();
    assert_eq!(solid, 3, "the patterned bar replaces its series fill");
}

#[test]
fn point_pattern_beats_its_point_gradient() {
    let (mut c, data) = plain_column();
    c.format.point_mut(0, 1).gradient = Some(red_blue(0.0));
    c.format.point_mut(0, 1).pattern = Some(pattern("horz"));
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(pattern_lines(&prims) > 5, "the point's pattern is drawn");
    assert!(gradient_bands(&prims).is_empty(), "the point's gradient is not banded");
}

#[test]
fn unrenderable_point_patterns_leave_the_bars_identical() {
    let (base, data) = plain_column();
    let baseline = render(&base, &data, 400.0, 300.0, &ApproxMeasure);
    let mut unknown = base.clone();
    unknown.format.point_mut(0, 1).pattern = Some(gridcraft_model::ChartPattern { preset: "notAPreset".into(), ..Default::default() });
    assert_eq!(baseline, render(&unknown, &data, 400.0, 300.0, &ApproxMeasure));
}

#[test]
fn area_pattern_fragments_stay_inside_the_plot() {
    let mut c = chart(ChartKind::Area);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let plot_color = [1, 2, 3, 255];
    c.format.plot_area.fill = Some(plot_color);
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { pattern: Some(pattern("diagCross")), ..Default::default() });
    let data = ChartData {
        categories: ["A", "B", "C", "D"].map(String::from).to_vec(),
        series: vec![series("S", &[10.0, 20.0, 30.0, 40.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(pattern_lines(&prims) + pattern_polygons(&prims) > 5, "the area is patterned");
    let (px, py, pw, ph) = prims
        .iter()
        .find_map(|p| match p {
            Prim::Rect { x, y, w, h, fill: Some(fill), .. } if *fill == plot_color => Some((*x, *y, *w, *h)),
            _ => None,
        })
        .expect("plot bounds");
    let inside = |q: &[f32; 2]| q[0] >= px - 0.5 && q[0] <= px + pw + 0.5 && q[1] >= py - 0.5 && q[1] <= py + ph + 0.5;
    for p in &prims {
        if let Prim::Line { color, pts, .. } = p
            && *color == [10, 20, 30, 255]
        {
            assert!(pts.iter().all(inside), "{q:?}", q = pts);
        }
        if let Prim::Polygon { fill, pts, .. } = p
            && *fill == [10, 20, 30, 255]
        {
            assert!(pts.iter().all(inside), "{q:?}", q = pts);
        }
    }
}

#[test]
fn pie_pattern_motifs_are_clipped_to_the_slice() {
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.x_title = None;
    c.y_title = None;
    c.data_labels = false;
    let data = ChartData {
        categories: ["A".into(), "B".into()].to_vec(),
        series: vec![series("S", &[1.0, 1.0], [20, 96, 130, 255], ChartKind::Pie)],
        ..Default::default()
    };
    // The same layout without patterns gives each slice's centre, radii and angles.
    let solid = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    let wedges: Vec<_> = solid
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, .. } => Some((*cx, *cy, *r_outer, *r_inner, *a0, *a1)),
            _ => None,
        })
        .collect();
    assert_eq!(wedges.len(), 2, "two slices");
    let colors = [[10, 20, 30, 255], [200, 30, 40, 255]];
    for (j, color) in colors.iter().enumerate() {
        c.format.point_mut(0, j as u16).pattern =
            Some(gridcraft_model::ChartPattern { preset: "diagCross".into(), foreground: *color, background: [255, 255, 255, 255] });
    }
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    for color in colors {
        let motifs =
            prims.iter().filter(|p| matches!(p, Prim::Line { color: actual, .. } | Prim::Polygon { fill: actual, .. } if *actual == color)).count();
        assert!(motifs > 5, "{color:?} motifs: {motifs}");
    }
    assert!(!prims.iter().any(|p| matches!(p, Prim::Wedge { fill, .. } if *fill == [20, 96, 130, 255])), "the palette wedge is replaced");
    // Each slice's motifs stay inside its own sector, never in the other slice.
    for (j, color) in colors.iter().enumerate() {
        let (cx, cy, r_outer, r_inner, a0, a1) = wedges[j];
        for p in &prims {
            let pts: &[[f32; 2]] = match p {
                Prim::Line { color: actual, pts, .. } if actual == color => pts,
                Prim::Polygon { fill: actual, pts, .. } if actual == color => pts,
                _ => continue,
            };
            for q in pts {
                let (dx, dy) = (q[0] - cx, q[1] - cy);
                let radius = (dx * dx + dy * dy).sqrt();
                assert!(radius <= r_outer + 0.5, "{q:?} is outside slice {j}'s radius");
                assert!(radius >= r_inner - 0.5, "{q:?} is inside slice {j}'s hole");
                let angle = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
                // A clipped motif can touch the shared radial edge exactly; that boundary belongs
                // to both slices and is not a point inside the other slice.
                let at_edge = |edge: f32| {
                    let delta = (angle - edge).rem_euclid(std::f32::consts::TAU);
                    delta.min(std::f32::consts::TAU - delta) < 0.02
                };
                let on_slice = (if a0 <= a1 { angle >= a0 - 0.01 && angle <= a1 + 0.01 } else { angle >= a0 - 0.01 || angle <= a1 + 0.01 })
                    || at_edge(a0)
                    || at_edge(a1);
                assert!(on_slice, "{q:?} at {angle} is outside slice {j}'s sector {a0}..{a1}");
            }
        }
    }
}

#[test]
fn slice_point_pattern_replaces_the_slice_and_beats_its_point_gradient() {
    for kind in [ChartKind::Pie, ChartKind::Doughnut] {
        let mut c = chart(kind);
        c.title = None;
        c.legend = LegendPos::None;
        c.x_title = None;
        c.y_title = None;
        c.data_labels = false;
        let data = ChartData {
            categories: ["A".into(), "B".into()].to_vec(),
            series: vec![series("S", &[1.0, 1.0], [20, 96, 130, 255], kind)],
            ..Default::default()
        };
        c.format.point_mut(0, 1).gradient = Some(red_blue(0.0));
        c.format.point_mut(0, 1).pattern = Some(pattern("horz"));
        let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
        assert!(pattern_lines(&prims) > 5, "{kind:?}: {} pattern lines", pattern_lines(&prims));
        assert!(gradient_bands(&prims).is_empty(), "{kind:?}: the point pattern beats the point gradient");
    }
}

#[test]
fn unknown_patterns_leave_the_drawing_identical() {
    let (base, data) = plain_column();
    let baseline = render(&base, &data, 400.0, 300.0, &ApproxMeasure);
    let mut unknown = base.clone();
    unknown.format.plot_area.pattern = Some(gridcraft_model::ChartPattern { preset: "notAPreset".into(), ..Default::default() });
    assert_eq!(baseline, render(&unknown, &data, 400.0, 300.0, &ApproxMeasure));
}

// ---------------------------------------------------------------- legend surface, display units, data labels

#[test]
fn axis_display_units_scale_tick_labels_and_name_the_unit() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    let data = ChartData {
        categories: ["A", "B", "C"].map(String::from).to_vec(),
        series: vec![series("North", &[12000.0, 23000.0, 31000.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    let plain = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(texts(&plain).contains(&"$5,000"), "unscaled labels stay: {:?}", texts(&plain));

    c.format.y_axis.display_unit = Some(1000.0);
    c.format.y_axis.display_unit_label = true;
    let scaled = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let labels: Vec<_> = scaled
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "y_axis" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(labels.iter().all(|t| !t.contains("5,000")), "tick labels are divided: {labels:?}");
    assert!(labels.contains(&"Thousands"), "unit label is drawn: {labels:?}");
    assert!(labels.contains(&"$5"), "5000 is shown as 5: {labels:?}");
}

#[test]
fn horizontal_value_axis_shows_its_display_unit() {
    let mut c = chart(ChartKind::BarClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.format.x_axis.display_unit = Some(1_000_000.0);
    c.format.x_axis.display_unit_label = true;
    let data = ChartData {
        categories: ["A", "B"].map(String::from).to_vec(),
        series: vec![series("North", &[2_000_000.0, 3_000_000.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let labels: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "x_axis" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&"Millions"), "{labels:?}");
    assert!(labels.iter().any(|t| t.starts_with('$') && t.ends_with('2')), "{labels:?}");
}

#[test]
fn data_label_options_compose_content_and_number_format() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.data_label_options = Some(ChartDataLabels {
        show_value: true,
        show_series_name: true,
        show_category_name: true,
        separator: Some(" | ".into()),
        number_format: Some("0.0".into()),
        ..Default::default()
    });
    let data = ChartData {
        categories: ["Q1", "Q2"].map(String::from).to_vec(),
        series: vec![series("North", &[12000.0, 23000.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let labels: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "data_labels" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&"12000.0 | North | Q1"), "{labels:?}");
    assert!(labels.contains(&"23000.0 | North | Q2"), "{labels:?}");
}

#[test]
fn data_label_text_and_fill_style_are_applied() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.data_label_options = Some(ChartDataLabels {
        fill: ChartSurface { fill: Some([9, 8, 7, 255]), border: Some([4, 5, 6, 255]), border_width: Some(1.0), ..Default::default() },
        text: gridcraft_model::ChartTextFormat { size: Some(7.0), color: Some([1, 2, 3, 255]), bold: Some(true), ..Default::default() },
        ..Default::default()
    });
    let data = ChartData {
        categories: ["Q1"].map(String::from).to_vec(),
        series: vec![series("North", &[12000.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    let prims = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    assert!(prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some([9, 8, 7, 255]), stroke: Some(([4, 5, 6, 255], 1.0)), .. })), "label fill box");
    assert!(
        prims.iter().any(
            |p| matches!(p, Prim::Text { role, size, color, bold, .. } if role == "data_labels" && *size == 7.0 && *color == [1, 2, 3, 255] && *bold)
        ),
        "label text style"
    );
}

#[test]
fn pie_percentage_and_position_options_move_the_label() {
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    let data = ChartData {
        categories: ["A", "B"].map(String::from).to_vec(),
        series: vec![series("Share", &[50.0, 50.0], [20, 96, 130, 255], c.kind)],
        ..Default::default()
    };
    c.format.data_label_options = Some(ChartDataLabels { show_percentage: true, ..Default::default() });
    let centered = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    c.format.data_label_options = Some(ChartDataLabels { show_percentage: true, position: Some("outsideEnd".into()), ..Default::default() });
    let outside = render(&c, &data, 400.0, 300.0, &ApproxMeasure);
    let (cx, cy) = centered
        .iter()
        .find_map(|p| match p {
            Prim::Wedge { cx, cy, .. } => Some((*cx, *cy)),
            _ => None,
        })
        .expect("pie centre");
    let label_distance = |prims: &[Prim]| {
        let (x, y) = prims
            .iter()
            .find_map(|p| match p {
                Prim::Text { x, y, role, text, .. } if role == "data_labels" && text.contains("50.0%") => Some((*x, *y)),
                _ => None,
            })
            .expect("percentage label");
        ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()
    };
    let inner = label_distance(&centered);
    let outer = label_distance(&outside);
    assert!(outer > inner + 1.0, "outsideEnd moves the label away from the slice centre: {inner} -> {outer}");
}

#[test]
fn legend_surface_fill_is_painted_behind_the_entries() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.legend = LegendPos::Bottom;
    let data = sample(ChartKind::ColumnClustered);
    let plain = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    assert!(!plain.iter().any(|p| matches!(p, Prim::Rect { fill: Some([9, 8, 7, 255]), .. })));

    c.format.legend = ChartSurface { fill: Some([9, 8, 7, 255]), border: Some([4, 5, 6, 255]), border_width: Some(1.0), ..Default::default() };
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let fill_at = prims
        .iter()
        .position(|p| matches!(p, Prim::Rect { fill: Some([9, 8, 7, 255]), stroke: Some(([4, 5, 6, 255], 1.0)), .. }))
        .expect("legend fill rectangle");
    let first_legend_text = prims.iter().position(|p| matches!(p, Prim::Text { role, .. } if role == "legend")).expect("legend text");
    assert!(fill_at < first_legend_text, "the fill sits behind the entries");
}

#[test]
fn explicit_default_label_options_keep_the_previous_output() {
    let c = chart(ChartKind::ColumnClustered);
    let data = sample(ChartKind::ColumnClustered);
    let baseline = render(&c, &data, 640.0, 400.0, &ApproxMeasure);

    let mut explicit = c.clone();
    explicit.format.data_label_options = Some(ChartDataLabels::default());
    assert_eq!(baseline, render(&explicit, &data, 640.0, 400.0, &ApproxMeasure));

    let mut units = c.clone();
    units.format.y_axis.display_unit = None;
    units.format.y_axis.display_unit_label = false;
    assert_eq!(baseline, render(&units, &data, 640.0, 400.0, &ApproxMeasure));
}

/// The data-label texts drawn for a chart, in drawing order.
fn data_labels(prims: &[Prim]) -> Vec<&str> {
    prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, role, .. } if role == "data_labels" => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn points(map: impl IntoIterator<Item = (u16, ChartPointLabels)>) -> ChartDataLabels {
    ChartDataLabels { number_format: Some("0".into()), points: map.into_iter().collect(), ..Default::default() }
}

fn column_data() -> ChartData {
    ChartData {
        categories: ["A", "B", "C"].map(String::from).to_vec(),
        series: vec![series("North", &[10.0, 20.0, 30.0], [20, 96, 130, 255], ChartKind::ColumnClustered)],
        ..Default::default()
    }
}

#[test]
fn a_group_point_delete_still_applies_when_the_series_has_its_own_points() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.format.data_label_options = Some(points([(0, ChartPointLabels { delete: true, ..Default::default() })]));
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(points([(1, ChartPointLabels { delete: true, ..Default::default() })])),
            ..Default::default()
        },
    );
    let data = column_data();
    let prims = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let labels = data_labels(&prims);
    assert!(!labels.contains(&"10"), "the group's delete applies to point 1: {labels:?}");
    assert!(!labels.contains(&"20"), "the series' delete applies to point 2: {labels:?}");
    assert!(labels.contains(&"30"), "the other points keep their labels: {labels:?}");
}

#[test]
fn a_caps_title_is_fitted_after_the_capitals_are_applied() {
    let mut c = chart(ChartKind::ColumnClustered);
    // `ß` uppercases to `SS`, so the painted title is twice as wide as the string that was fitted.
    c.title = Some("ß".repeat(40));
    c.format.text.insert("title".into(), gridcraft_model::ChartTextFormat { caps: Some(true), ..Default::default() });
    let prims = render(&c, &sample(c.kind), 480.0, 320.0, &ApproxMeasure);
    let (text, size) = prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { text, size, role, .. } if role == "title" => Some((text.clone(), *size)),
            _ => None,
        })
        .expect("the chart draws its title");
    assert!(text.chars().all(|ch| ch != 'ß'), "the painted title is uppercase: {text}");
    let width = ApproxMeasure.text_width(&text, size, false);
    let area_w = 480.0 - 2.0 * (480.0_f32.min(320.0) * 0.04).clamp(2.0, 10.0);
    assert!(width <= area_w + 0.5, "the painted title fits the chart width: {width} > {area_w}");
}

#[test]
fn deleted_point_label_is_not_drawn() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.data_label_options = Some(points([(1, ChartPointLabels { delete: true, ..Default::default() })]));
    let prims = render(&c, &column_data(), 640.0, 400.0, &ApproxMeasure);
    assert_eq!(data_labels(&prims), ["10", "30"]);
}

#[test]
fn point_flags_replace_the_chart_wide_parts() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.data_label_options = Some(points([(
        1,
        ChartPointLabels { show_value: Some(false), show_series_name: Some(true), show_category_name: Some(true), ..Default::default() },
    )]));
    let prims = render(&c, &column_data(), 640.0, 400.0, &ApproxMeasure);
    assert_eq!(data_labels(&prims), ["10", "North, B", "30"]);
}

#[test]
fn point_number_format_position_and_fill_override_the_chart() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.data_label_options = Some(points([(
        0,
        ChartPointLabels {
            number_format: Some("0.00".into()),
            position: Some("center".into()),
            fill: ChartSurface { fill: Some([9, 8, 7, 255]), ..Default::default() },
            ..Default::default()
        },
    )]));
    let prims = render(&c, &column_data(), 640.0, 400.0, &ApproxMeasure);
    assert_eq!(data_labels(&prims), ["10.00", "20", "30"]);
    assert!(prims.iter().any(|p| matches!(p, Prim::Rect { fill: Some([9, 8, 7, 255]), .. })), "per-point label backdrop");
    let y = prims
        .iter()
        .find_map(|p| match p {
            Prim::Text { text, role, y, .. } if role == "data_labels" && text == "10.00" => Some(*y),
            _ => None,
        })
        .expect("point label");
    let mut plain = c.clone();
    plain.format.data_label_options = Some(points([(0, ChartPointLabels { number_format: Some("0.00".into()), ..Default::default() })]));
    let plain_y = render(&plain, &column_data(), 640.0, 400.0, &ApproxMeasure)
        .iter()
        .find_map(|p| match p {
            Prim::Text { text, role, y, .. } if role == "data_labels" && text == "10.00" => Some(*y),
            _ => None,
        })
        .expect("plain point label");
    assert_ne!(y, plain_y, "the point position moves its label");
}

#[test]
fn legend_key_swatch_is_drawn_before_the_label_text() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = None;
    c.legend = LegendPos::None;
    c.format.data_label_options = Some(ChartDataLabels { show_legend_key: true, ..points([]) });
    let swatch = |prims: &[Prim]| {
        prims.iter().filter(|p| matches!(p, Prim::Rect { w, h, fill: Some([20, 96, 130, 255]), .. } if (w - h).abs() < 0.01 && *w < 10.0)).count()
    };
    let prims = render(&c, &column_data(), 640.0, 400.0, &ApproxMeasure);
    assert_eq!(swatch(&prims), 3, "one swatch per label");
    let text_at = prims.iter().position(|p| matches!(p, Prim::Text { text, role, .. } if role == "data_labels" && text == "10")).unwrap();
    let swatch_at =
        prims.iter().position(|p| matches!(p, Prim::Rect { w, h, fill: Some([20, 96, 130, 255]), .. } if (w - h).abs() < 0.01 && *w < 10.0)).unwrap();
    assert!(swatch_at < text_at, "the swatch precedes its text");

    // A point can turn the swatch off while the chart-wide flag stays on.
    c.format.data_label_options =
        Some(ChartDataLabels { show_legend_key: true, ..points([(2, ChartPointLabels { show_legend_key: Some(false), ..Default::default() })]) });
    assert_eq!(swatch(&render(&c, &column_data(), 640.0, 400.0, &ApproxMeasure)), 2);
}

#[test]
fn empty_point_map_keeps_the_previous_output() {
    let c = chart(ChartKind::ColumnClustered);
    let data = sample(ChartKind::ColumnClustered);
    let baseline = render(&c, &data, 640.0, 400.0, &ApproxMeasure);
    let mut explicit = c.clone();
    explicit.format.data_label_options = Some(ChartDataLabels::default());
    assert_eq!(baseline, render(&explicit, &data, 640.0, 400.0, &ApproxMeasure));
}

/// Shape Fill on a pie series is stored on the series format; it has to reach every slice, with a
/// slice's own override still winning and a transparent fill hiding the slices.
#[test]
fn an_explicit_pie_series_fill_reaches_the_slices_under_point_overrides() {
    let mut c = chart(ChartKind::Pie);
    c.title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    let palette: Rgba = [10, 20, 30, 255];
    let red: Rgba = [200, 10, 10, 255];
    let blue: Rgba = [10, 10, 200, 255];
    let d = ChartData {
        categories: ["A", "B", "C"].map(String::from).to_vec(),
        series: vec![series("S", &[1.0, 1.0, 1.0], palette, ChartKind::Pie)],
        ..Default::default()
    };
    let fills = |prims: &[Prim]| {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Wedge { fill, .. } => Some(*fill),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let baseline = fills(&render(&c, &d, 480.0, 320.0, &ApproxMeasure));
    assert_eq!(baseline.len(), 3, "three slices paint with the automatic palette");

    let mut spec = gridcraft_model::ChartSeriesFormat { fill_color: Some(red), ..Default::default() };
    c.format.series.insert(0, spec.clone());
    assert_eq!(fills(&render(&c, &d, 480.0, 320.0, &ApproxMeasure)), vec![red; 3], "the series fill paints all slices");

    spec.points.insert(1, gridcraft_model::ChartPointFormat { fill_color: Some(blue), ..Default::default() });
    c.format.series.insert(0, spec.clone());
    assert_eq!(fills(&render(&c, &d, 480.0, 320.0, &ApproxMeasure)), vec![red, blue, red], "a point override wins");

    spec.fill_color = Some([0, 0, 0, 0]);
    c.format.series.insert(0, spec);
    let fills = fills(&render(&c, &d, 480.0, 320.0, &ApproxMeasure));
    assert_eq!(fills.iter().filter(|f| f[3] == 0).count(), 2, "No Fill hides the slices without an override");
    assert!(fills.contains(&blue), "the point override stays visible");
}

/// A point delete recorded on one series must not hide that point in the other series.
#[test]
fn a_series_local_point_delete_leaves_other_series_labels_alone() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = true;
    c.format.data_label_options = Some(ChartDataLabels {
        points: std::iter::once((0, gridcraft_model::ChartPointLabels { delete: true, ..Default::default() })).collect(),
        ..Default::default()
    });
    c.format.series.insert(
        1,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(ChartDataLabels {
                points: std::iter::once((0, gridcraft_model::ChartPointLabels { show_value: Some(true), ..Default::default() })).collect(),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let label = |si, value, name| crate::render::point_label(&c, si, 0, value, ("0", name, None, None));
    assert!(label(0, 1.0, "A").is_none(), "the first series deletes point 0");
    assert!(label(1, 2.0, "B").is_some_and(|l| l.text == "2"), "the second series keeps its own point 0");
}

/// A series label block imported from a point-only `c:ser/c:dLbls` keeps the group's content
/// settings and applies only its own point overrides.
#[test]
fn a_point_only_series_label_block_inherits_the_group_content() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = true;
    c.format.data_label_options = Some(ChartDataLabels { show_value: false, show_category_name: true, ..Default::default() });
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(ChartDataLabels {
                points: std::iter::once((1, ChartPointLabels { delete: true, ..Default::default() })).collect(),
                ..Default::default()
            }),
            data_labels_inherit: true,
            ..Default::default()
        },
    );
    let label = crate::render::point_label(&c, 0, 0, 12.0, ("0", "North", Some("Q1"), None)).expect("point 0 label");
    assert_eq!(label.text, "Q1", "the group's category-only content still applies");
    assert!(crate::render::point_label(&c, 0, 1, 34.0, ("0", "North", Some("Q2"), None)).is_none(), "the series-local point delete still applies");
}

/// Without a chart-group block, a point-only series block still applies its content overrides
/// to the default value-only label settings.
#[test]
fn a_point_only_series_label_block_uses_default_content_without_group_options() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = true;
    c.format.data_label_options = None;
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(ChartDataLabels {
                points: std::iter::once((0, ChartPointLabels { show_value: Some(false), show_category_name: Some(true), ..Default::default() }))
                    .collect(),
                ..Default::default()
            }),
            data_labels_inherit: true,
            ..Default::default()
        },
    );
    let label = crate::render::point_label(&c, 0, 0, 12.0, ("0", "North", Some("Q1"), None)).expect("point 0 label");
    assert_eq!(label.text, "Q1", "the point's category flag overrides the default value-only label");
}

#[test]
fn a_series_label_block_supplies_fill_and_text_when_the_point_does_not() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = true;
    let fill = gridcraft_model::ChartSurface { fill: Some([1, 2, 3, 255]), ..Default::default() };
    let text = gridcraft_model::ChartTextFormat { size: Some(14.0), ..Default::default() };
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(ChartDataLabels { fill: fill.clone(), text: text.clone(), ..Default::default() }),
            data_labels_inherit: true,
            ..Default::default()
        },
    );
    let label = crate::render::point_label(&c, 0, 0, 12.0, ("0", "North", None, None)).expect("series label");
    assert_eq!(label.fill, Some(&fill));
    assert_eq!(label.text_format, None);
    assert_eq!(label.series_text_format, Some(&text));
}

#[test]
fn a_series_label_block_inherits_the_group_number_format() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = true;
    c.format.data_label_options = Some(ChartDataLabels { number_format: Some("0.00".into()), ..Default::default() });
    c.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(ChartDataLabels { show_series_name: true, ..Default::default() }),
            ..Default::default()
        },
    );
    let label = crate::render::point_label(&c, 0, 0, 12.0, ("0", "North", None, None)).expect("label");
    assert!(label.text.contains("12.00"), "the group number format applies to the series block: {}", label.text);
}

#[test]
fn an_explicit_source_link_uses_the_series_format_over_the_group() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.data_labels = true;
    c.format.data_label_options = Some(ChartDataLabels { number_format: Some("0.00".into()), ..Default::default() });
    let mut series_labels = ChartDataLabels { number_format_linked: true, ..Default::default() };
    series_labels.points.insert(1, ChartPointLabels { number_format_linked: true, ..Default::default() });
    c.format.series.insert(0, gridcraft_model::ChartSeriesFormat { data_labels: Some(series_labels), ..Default::default() });
    let series_label = crate::render::point_label(&c, 0, 0, 12.0, ("0", "North", None, None)).expect("series label");
    assert_eq!(series_label.text, "12", "a series source link uses the source format, not the group's 0.00");
    let point_label = crate::render::point_label(&c, 0, 1, 12.0, ("0", "North", None, None)).expect("point label");
    assert_eq!(point_label.text, "12", "a point source link uses the source format, not the group's 0.00");
    if let Some(style) = c.format.series.get_mut(&0).and_then(|style| style.data_labels.as_mut()) {
        style.number_format_linked = false;
        if let Some(point) = style.points.get_mut(&1) {
            point.number_format_linked = false;
        }
    }
    let inherited = crate::render::point_label(&c, 0, 0, 12.0, ("0", "North", None, None)).expect("inherited label");
    assert_eq!(inherited.text, "12.00", "an omitted numFmt still inherits the group format");
}

#[derive(Default)]
struct WideFontMeasure;

impl crate::Measure for WideFontMeasure {
    fn text_width(&self, text: &str, size: f32, _bold: bool) -> f32 {
        text.chars().count() as f32 * size * 0.5
    }

    fn text_width_styled(&self, text: &str, size: f32, bold: bool, format: &gridcraft_model::ChartTextFormat) -> f32 {
        if format.name.is_some() { self.text_width(text, size, bold) * 8.0 } else { self.text_width(text, size, bold) }
    }
}

#[test]
fn a_title_with_an_explicit_typeface_is_fitted_with_that_font() {
    let mut c = chart(ChartKind::ColumnClustered);
    c.title = Some("A very long title with an explicit typeface".into());
    c.legend = LegendPos::None;
    c.format.text.insert("title".into(), gridcraft_model::ChartTextFormat { name: Some("Wide".into()), ..Default::default() });
    let prims = render(&c, &sample(ChartKind::ColumnClustered), 120.0, 100.0, &WideFontMeasure);
    let text = prims.iter().find_map(|p| match p {
        Prim::Text { role, text, .. } if role == "title" => Some(text.as_str()),
        _ => None,
    });
    assert!(text.is_some_and(|t| t.contains('…')), "the painted wide font must decide the fit: {text:?}");
}

#[test]
fn a_histogram_label_picker_uses_bins_not_source_values() {
    let vals = [1.0, 2.0, 3.0, 4.0];
    let data = ChartData { series: vec![series("h", &vals, [10, 20, 30, 255], ChartKind::Histogram)], ..Default::default() };
    let count = crate::histogram_label_count(&data);
    assert!(count > 0 && count < vals.len(), "four observations render {count} bin labels");
}
