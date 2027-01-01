//! Render-level coverage for the modelled effects (see `render::effects`).

use gridcraft_model::{
    Chart, ChartBlur, ChartEffects, ChartGlow, ChartReflection, ChartSeriesFormat, ChartShadow, ChartSoftEdge, ChartTextFormat, LegendPos,
};

use super::{ApproxMeasure, ChartData, ChartKind, Prim, chart, render, sample, series};

fn rendered(c: &Chart, kind: ChartKind) -> Vec<Prim> {
    render(c, &sample(kind), 480.0, 320.0, &ApproxMeasure)
}

#[test]
fn default_effects_do_not_change_the_output() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    // Explicitly setting the default block (and an explicit default series format) takes the
    // effects code path but must emit nothing.
    with.format.chart_area.effects = ChartEffects::default();
    with.format.plot_area.effects = ChartEffects::default();
    with.format.series.insert(0, ChartSeriesFormat { effects: ChartEffects::default(), ..Default::default() });
    assert_eq!(before, rendered(&with, kind));
}

#[test]
fn default_text_effects_do_not_change_the_output() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    // Explicit empty effect blocks take the text-effect code path but must emit nothing.
    for role in ["chart", "title", "x_axis_title", "y_axis_title", "x_axis", "y_axis", "legend", "data_labels"] {
        with.format.text.insert(role.into(), ChartTextFormat { effects: ChartEffects::default(), ..Default::default() });
    }
    assert_eq!(before, rendered(&with, kind));
}

fn title_shadow() -> ChartTextFormat {
    ChartTextFormat {
        effects: ChartEffects {
            outer_shadow: Some(ChartShadow {
                color: Some([255, 0, 0, 255]),
                alpha: Some(50),
                distance: Some(4.0),
                direction: Some(90.0),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn text_outer_shadow_adds_an_offset_copy_behind_the_title() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.text.insert("title".into(), title_shadow());
    let prims = rendered(&with, kind);
    let title = prims.iter().position(|p| matches!(p, Prim::Text { role, color, .. } if role == "title" && color[3] == 255)).expect("title");
    let Prim::Text { x, y, text: main, format, .. } = &prims[title] else { panic!("title is text") };
    let Prim::Text { x: sx, y: sy, text, color, format: copy, .. } = &prims[title - 1] else {
        panic!("the shadow copy is directly behind the title")
    };
    assert_eq!(text, main);
    assert!((sx - x).abs() < 0.01 && (sy - y - 4.0).abs() < 0.01, "offset along 90° (down): {sx},{sy} vs {x},{y}");
    assert_eq!(&color[..3], &[255, 0, 0]);
    assert!((126..=129).contains(&color[3]), "50% alpha: {color:?}");
    assert_eq!(copy.effects, ChartEffects::default(), "copies carry no effects");
    assert_eq!(format.effects.outer_shadow.as_ref(), title_shadow().effects.outer_shadow.as_ref());
}

#[test]
fn text_shadow_reaches_every_text_role() {
    let kind = ChartKind::ColumnClustered;
    for role in ["title", "x_axis_title", "y_axis_title", "x_axis", "y_axis", "legend", "data_labels"] {
        let mut with = chart(kind);
        with.format.text.insert(role.into(), title_shadow());
        let prims = rendered(&with, kind);
        let main = prims
            .iter()
            .position(|p| matches!(p, Prim::Text { role: actual, color, .. } if actual == role && color[3] == 255))
            .unwrap_or_else(|| panic!("{role} text"));
        assert!(
            matches!(&prims[main - 1], Prim::Text { color, role: actual, .. } if actual == role && color[3] < 255),
            "{role} shadow copy is the primitive before it"
        );
    }
}

#[test]
fn text_glow_adds_more_than_two_copies() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.text.insert(
        "title".into(),
        ChartTextFormat {
            effects: ChartEffects {
                glow: Some(ChartGlow { color: Some([0, 128, 0, 255]), alpha: Some(100), radius: Some(3.0) }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let prims = rendered(&with, kind);
    let title = prims.iter().position(|p| matches!(p, Prim::Text { role, color, .. } if role == "title" && color[3] == 255)).expect("title");
    let copies = prims[..title]
        .iter()
        .filter(|p| matches!(p, Prim::Text { text, color, .. } if text == "Quarterly Sales" && color[..3] == [0, 128, 0] && color[3] < 255))
        .count();
    assert!(copies > 2, "a glow is a fan of copies: {copies}");
}

#[test]
fn zero_radius_text_glow_is_a_no_op() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    with.format.text.insert(
        "title".into(),
        ChartTextFormat {
            effects: ChartEffects { glow: Some(ChartGlow { radius: Some(0.0), ..Default::default() }), ..Default::default() },
            ..Default::default()
        },
    );
    let after = rendered(&with, kind);
    assert_eq!(after.len(), before.len(), "zero radius emits no copies");
    assert!(!after.iter().any(|p| matches!(p, Prim::Text { role, color, .. } if role == "title" && color[3] < 255)));
}

#[test]
fn outer_shadow_adds_an_offset_copy_behind_the_surface() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    with.format.chart_area.effects.outer_shadow =
        Some(ChartShadow { color: Some([255, 0, 0, 255]), alpha: Some(50), distance: Some(6.0), direction: Some(0.0), ..Default::default() });
    let after = rendered(&with, kind);
    assert_eq!(after.len(), before.len() + 1, "one offset copy, no blur");
    let Prim::Rect { x, y, fill: Some(fill), .. } = after[0] else { panic!("shadow copy first: {:?}", after[0]) };
    assert!((x - 6.0).abs() < 0.01 && y.abs() < 0.01, "offset right along direction 0°: {x},{y}");
    assert_eq!(&fill[..3], &[255, 0, 0]);
    assert!((126..=129).contains(&fill[3]), "50% alpha: {:?}", fill);
}

#[test]
fn series_shadow_is_drawn_behind_bars() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let data = sample(kind);
    let before = render(&plain, &data, 480.0, 320.0, &ApproxMeasure);
    let mut with = plain.clone();
    with.format.series.insert(
        0,
        ChartSeriesFormat {
            effects: ChartEffects {
                outer_shadow: Some(ChartShadow {
                    color: Some([0, 0, 255, 255]),
                    alpha: Some(40),
                    distance: Some(3.0),
                    direction: Some(90.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let after = render(&with, &data, 480.0, 320.0, &ApproxMeasure);
    assert!(after.len() > before.len(), "shadow copies were added");
    let shadow_indices: Vec<usize> =
        after.iter().enumerate().filter_map(|(i, p)| matches!(p, Prim::Rect { fill: Some([0, 0, 255, 102]), .. }).then_some(i)).collect();
    assert!(!shadow_indices.is_empty(), "40% blue bar shadow");
    let color = data.series[0].color;
    let bars: Vec<_> = after
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Prim::Rect { x, y, w, h, fill: Some(fill), .. } if *fill == color && *h > 10.0 => Some((i, *x, *y, *w, *h)),
            _ => None,
        })
        .collect();
    assert!(!bars.is_empty(), "the series bars are drawn");
    for (bar_idx, x, y, w, h) in bars {
        let shadow_idx = shadow_indices
            .iter()
            .copied()
            .find(|&i| match after[i] {
                Prim::Rect { x: sx, y: sy, w: sw, h: sh, .. } => {
                    (sx - x).abs() < 0.01 && (sw - w).abs() < 0.01 && (sh - h).abs() < 0.01 && (sy - y).abs() > 0.1
                }
                _ => false,
            })
            .unwrap_or_else(|| panic!("shadow for bar at {x},{y},{w},{h}"));
        assert!(shadow_idx < bar_idx, "shadow {shadow_idx} paints behind bar {bar_idx}");
    }
}

#[test]
fn glow_is_a_single_raster_layer() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    with.format.chart_area.effects.glow = Some(ChartGlow { color: Some([0, 128, 0, 255]), alpha: Some(100), radius: Some(8.0) });
    let after = rendered(&with, kind);
    assert_eq!(after.len(), before.len() + 1, "a glow is one blurred image: {} vs {}", after.len(), before.len());
    assert!(matches!(&after[0], Prim::Image { mime, .. } if mime == "image/png"), "glow image: {:?}", after[0]);
}

#[test]
fn zero_radius_effects_are_no_ops() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    with.format.chart_area.effects.glow = Some(ChartGlow { radius: Some(0.0), ..Default::default() });
    with.format.chart_area.effects.soft_edge = Some(ChartSoftEdge { radius: 0.0 });
    with.format.chart_area.effects.inner_shadow = Some(ChartShadow { blur: Some(0.0), distance: Some(0.0), ..Default::default() });
    assert_eq!(before, rendered(&with, kind));
}

#[test]
fn inner_shadow_and_soft_edge_are_painted_over_an_opaque_fill() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.series.insert(
        0,
        ChartSeriesFormat {
            effects: ChartEffects {
                inner_shadow: Some(ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(80), blur: Some(4.0), ..Default::default() }),
                soft_edge: Some(ChartSoftEdge { radius: 4.0 }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let prims = rendered(&with, kind);
    let fill = prims.iter().position(|p| matches!(p, Prim::Image { fallback: Some(_), .. }));
    let shadow = prims.iter().position(|p| matches!(p, Prim::Image { fallback: None, .. }));
    let (Some(fill), Some(shadow)) = (fill, shadow) else { panic!("a feathered fill and an inner-shadow raster: {prims:?}") };
    assert!(fill < shadow, "the inner shadow is painted after the soft-edge fill: fill={fill}, shadow={shadow}");
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Polygon { fill: [0, 0, 0, a], .. } if *a > 0)),
        "the blurred inner shadow no longer uses an approximation ring"
    );
}

#[test]
fn reflection_on_an_area_polygon_emits_mirrored_strips_below_it() {
    let kind = ChartKind::Area;
    let mut with = chart(kind);
    with.format.series.insert(
        0,
        ChartSeriesFormat {
            effects: ChartEffects {
                reflection: Some(ChartReflection { distance: Some(4.0), size_y: Some(50.0), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let prims = rendered(&with, kind);
    let bottom = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Polygon { pts, fill, .. } if fill == &[20, 96, 130, 255] => pts.iter().map(|q| q[1]).reduce(f32::max),
            _ => None,
        })
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(bottom.is_finite(), "the area polygon was drawn");
    let mirrored = prims
        .iter()
        .filter(|p| {
            matches!(p, Prim::Polygon { pts, fill: [20, 96, 130, a], .. }
                if *a > 0 && *a < 255 && pts.iter().all(|q| q[1] >= bottom - 0.01))
        })
        .count();
    assert!(mirrored > 1, "mirrored fading strips below the polygon: {mirrored}");
}

#[test]
fn an_area_reflection_keeps_its_strips_clear_of_the_series_border() {
    let kind = ChartKind::Area;
    let series_color = [20, 96, 130, 255];
    let border = [0, 0, 0, 255];
    let mut with = chart(kind);
    with.format.series.insert(
        0,
        ChartSeriesFormat {
            border_width: Some(2.0),
            line_color: Some(border),
            effects: ChartEffects {
                reflection: Some(ChartReflection {
                    distance: Some(4.0),
                    size_y: Some(50.0),
                    start_alpha: Some(100),
                    end_alpha: Some(100),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let prims = rendered(&with, kind);
    let filled: Vec<_> = prims.iter().filter(|p| matches!(p, Prim::Polygon { fill, .. } if *fill == series_color)).collect();
    assert!(filled.len() > 1, "the area fill and its reflection strips share the series colour: {}", filled.len());
    for p in filled {
        assert!(matches!(p, Prim::Polygon { stroke: None, .. }), "the series restyling does not stroke the fill or reflection strips: {p:?}");
    }
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Line { color, width, .. } if *color == border && (*width - 2.0).abs() < 1e-3)),
        "the configured area border is still its own contour run"
    );
}

#[test]
fn reflection_on_a_pie_wedge_emits_mirrored_polygons() {
    let kind = ChartKind::Pie;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    assert!(!before.iter().any(|p| matches!(p, Prim::Polygon { .. })), "a pie has no polygons without effects");
    let mut with = plain.clone();
    with.format.series.insert(
        0,
        ChartSeriesFormat {
            effects: ChartEffects {
                reflection: Some(ChartReflection { distance: Some(2.0), size_y: Some(40.0), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let after = rendered(&with, kind);
    let mirrored = after.iter().filter(|p| matches!(p, Prim::Polygon { fill: [_, _, _, a], .. } if *a > 0)).count();
    assert!(mirrored > 0, "wedge reflection emits mirrored polygon strips");
}

#[test]
fn effect_raster_bounds_are_finite_and_inside_the_chart_canvas() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.chart_area.effects = ChartEffects {
        blur: Some(gridcraft_model::ChartBlur { radius: 6.0 }),
        outer_shadow: Some(ChartShadow { distance: Some(8.0), direction: Some(45.0), blur: Some(6.0), ..Default::default() }),
        glow: Some(ChartGlow { radius: Some(5.0), ..Default::default() }),
        soft_edge: Some(ChartSoftEdge { radius: 4.0 }),
        inner_shadow: Some(ChartShadow { blur: Some(3.0), distance: Some(2.0), ..Default::default() }),
        ..Default::default()
    };
    let prims = rendered(&with, kind);
    let mut images = 0;
    for p in &prims {
        if let Prim::Image { x, y, w, h, .. } = p {
            images += 1;
            assert!(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite(), "{p:?}");
            assert!(*w > 0.0 && *h > 0.0 && *w <= 4096.0 && *h <= 4096.0, "{p:?}");
            assert!(
                *x >= -64.0 && *y >= -64.0 && *x + *w <= 480.0 + 64.0 && *y + *h <= 320.0 + 64.0,
                "the layer stays on the 480x320 canvas within effect padding: {x},{y},{w},{h}"
            );
        }
    }
    assert!(images >= 3, "blur, shadow, glow, soft edge and inner shadow rasterise: {images}");
}

#[test]
fn a_gradient_filled_surface_gets_no_solid_soft_edge_bands() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.chart_area.gradient = Some(gridcraft_model::ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]));
    with.format.chart_area.effects.soft_edge = Some(ChartSoftEdge { radius: 6.0 });
    let mut crisp = with.clone();
    crisp.format.chart_area.effects = ChartEffects::default();
    let prims = rendered(&with, kind);
    assert_eq!(prims, rendered(&crisp, kind), "a gradient fill skips the soft-edge bands instead of painting solid colour over it");
}

#[test]
fn an_unfilled_plot_area_with_blur_emits_no_transparent_image() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.plot_area.effects.blur = Some(ChartBlur { radius: 4.0 });
    let prims = rendered(&with, kind);
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Image { .. })),
        "a blurred unfilled plot area must not rasterise a transparent replacement image: {:?}",
        prims.iter().filter(|p| matches!(p, Prim::Image { .. })).collect::<Vec<_>>()
    );

    let border = [12, 34, 56, 255];
    let mut bordered = with;
    bordered.format.plot_area.border = Some(border);
    bordered.format.plot_area.border_width = Some(2.0);
    let prims = rendered(&bordered, kind);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Image { .. })), "the blur is still skipped for the unfilled plot");
    assert!(
        prims
            .iter()
            .any(|p| matches!(p, Prim::Rect { fill: None, stroke: Some((color, width)), .. } if *color == border && (*width - 2.0).abs() < 1e-3)),
        "the configured plot border stays drawn"
    );
}

#[test]
fn a_blurred_area_keeps_its_configured_border() {
    let kind = ChartKind::Area;
    let mut c = chart(kind);
    let border = [12, 34, 56, 255];
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            border_width: Some(2.0),
            line_color: Some(border),
            effects: ChartEffects { blur: Some(ChartBlur { radius: 2.0 }), ..Default::default() },
            ..Default::default()
        },
    );
    let prims = rendered(&c, kind);
    assert!(prims.iter().any(|p| matches!(p, Prim::Image { .. })), "the blur rasterises the area fill");
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Line { color, width, .. } if *color == border && (*width - 2.0).abs() < 1e-3)),
        "the area border is emitted as a contour run over the replacement fill"
    );
}

#[test]
fn an_oversized_shape_blur_falls_back_to_the_crisp_fill() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.chart_area.effects.blur = Some(gridcraft_model::ChartBlur { radius: 50.0 });
    let prims = rendered(&with, kind);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Image { .. })), "a blur whose convolution exceeds the drawing allowance keeps the crisp fill");
    assert!(matches!(prims.first(), Some(Prim::Rect { fill: Some(_), .. })), "the chart-area fill is still drawn");
}

#[test]
fn the_raster_work_allowance_is_cumulative_across_a_drawing() {
    let kind = ChartKind::ColumnClustered;
    let mut only_plot = chart(kind);
    // The plot area needs a fill to blur: an unfilled one has nothing to rasterise.
    only_plot.format.plot_area.fill = Some([255, 255, 255, 255]);
    only_plot.format.plot_area.effects.blur = Some(gridcraft_model::ChartBlur { radius: 30.0 });
    assert!(rendered(&only_plot, kind).iter().any(|p| matches!(p, Prim::Image { .. })), "the plot-area blur alone fits the drawing allowance");
    let mut both = only_plot;
    both.format.chart_area.effects.blur = Some(gridcraft_model::ChartBlur { radius: 30.0 });
    let prims = rendered(&both, kind);
    let images = prims.iter().filter(|p| matches!(p, Prim::Image { .. })).count();
    assert_eq!(images, 1, "the chart-area blur spends the allowance and the plot-area blur falls back to its crisp fill");
}

#[test]
fn a_pattern_filled_area_keeps_its_configured_border() {
    let kind = ChartKind::Area;
    let mut c = chart(kind);
    let border = [12, 34, 56, 255];
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            border_width: Some(2.0),
            line_color: Some(border),
            pattern: Some(gridcraft_model::ChartPattern { preset: "pct20".into(), foreground: [10, 20, 30, 255], background: [240, 240, 240, 255] }),
            ..Default::default()
        },
    );
    let prims = rendered(&c, kind);
    assert!(
        prims.iter().any(|p| matches!(p, Prim::Line { color, width, .. } if *color == border && (*width - 2.0).abs() < 1e-3)),
        "the pattern area emits one border contour over its clipped fill"
    );
}

#[test]
fn a_sharp_area_shadow_can_extend_below_the_plot() {
    let kind = ChartKind::Area;
    let mut c = chart(kind);
    c.legend = LegendPos::None;
    c.title = None;
    let red = [255, 0, 0, 255];
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            effects: ChartEffects {
                outer_shadow: Some(ChartShadow {
                    color: Some(red),
                    alpha: Some(100),
                    distance: Some(8.0),
                    direction: Some(90.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let prims = rendered(&c, kind);
    let bottom_of = |color: [u8; 4]| {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Polygon { pts, fill, .. } if *fill == color => pts.iter().map(|q| q[1]).reduce(f32::max),
                _ => None,
            })
            .fold(f32::NEG_INFINITY, f32::max)
    };
    let area = bottom_of([20, 96, 130, 255]);
    let shadow = bottom_of(red);
    assert!(area.is_finite() && shadow.is_finite(), "the area and its shadow were drawn");
    assert!(shadow > area + 7.0, "the sharp shadow extends below the area baseline: area {area}, shadow {shadow}");
}

#[test]
fn a_clipped_area_border_is_not_closed_along_the_plot_edge() {
    let kind = ChartKind::Area;
    let mut c = chart(kind);
    c.legend = LegendPos::None;
    c.title = None;
    let border = [12, 34, 56, 255];
    // The area's value is above the axis maximum, so its outline is clipped to the plot.
    c.format.y_axis.maximum = Some(1.0);
    c.format.series.insert(0, ChartSeriesFormat { border_width: Some(2.0), line_color: Some(border), ..Default::default() });
    let data =
        ChartData { categories: vec!["A".into()], series: vec![series("S", &[10.0], [20, 96, 130, 255], ChartKind::Area)], ..Default::default() };
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Polygon { stroke: Some(_), .. })),
        "the area border is not a closed polygon on the clipped outline"
    );
    let border_lines: Vec<&Vec<[f32; 2]>> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { pts, color, .. } if *color == border => Some(pts),
            _ => None,
        })
        .collect();
    assert!(!border_lines.is_empty(), "the border follows the area's contour");
    let top = border_lines.iter().flat_map(|pts| pts.iter()).map(|p| p[1]).fold(f32::INFINITY, f32::min);
    for pts in border_lines {
        for pair in pts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let horizontal = (a[1] - b[1]).abs() < 0.01 && (a[0] - b[0]).abs() > 0.01;
            assert!(!(horizontal && (a[1] - top).abs() < 0.01), "the clipped border has no horizontal segment along the plot top: {pts:?}");
        }
    }
}

#[test]
fn a_thin_area_border_keeps_its_configured_width() {
    let kind = ChartKind::Area;
    let mut c = chart(kind);
    c.legend = LegendPos::None;
    c.title = None;
    let border = [12, 34, 56, 255];
    c.format.series.insert(0, ChartSeriesFormat { border_width: Some(0.05), line_color: Some(border), ..Default::default() });
    let data = ChartData {
        categories: vec!["A".into(), "B".into()],
        series: vec![series("S", &[10.0, 20.0], [20, 96, 130, 255], ChartKind::Area)],
        ..Default::default()
    };
    let prims = render(&c, &data, 480.0, 320.0, &ApproxMeasure);
    let widths: Vec<f32> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { color, width, .. } if *color == border => Some(*width),
            _ => None,
        })
        .collect();
    assert!(!widths.is_empty(), "the area border follows the contour");
    assert!(widths.iter().all(|w| (*w - 0.05).abs() < 1e-6), "thin border widths stay as configured: {widths:?}");
}

#[test]
fn an_oversized_soft_edge_area_fallback_keeps_the_border_on_the_original_outline() {
    let kind = ChartKind::Area;
    let mut c = chart(kind);
    c.legend = LegendPos::None;
    c.title = None;
    let border = [12, 34, 56, 255];
    let series_color = [20, 96, 130, 255];
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            border_width: Some(2.0),
            line_color: Some(border),
            effects: ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() },
            ..Default::default()
        },
    );
    // A rectangular area strip wider than the 4096-pixel raster limit: the soft edge falls back to
    // the inset vector fill.
    let data = ChartData {
        categories: vec!["A".into(), "B".into()],
        series: vec![series("S", &[10.0, 10.0], series_color, ChartKind::Area)],
        ..Default::default()
    };
    // Two categories across a 9000-point chart put the strip's end points 4500 points apart,
    // wider than the 4096-pixel raster limit.
    let prims = render(&c, &data, 9000.0, 300.0, &ApproxMeasure);
    assert!(!prims.iter().any(|p| matches!(p, Prim::Image { .. })), "the oversized soft edge cannot rasterise");
    let bbox = |pts: &[[f32; 2]]| {
        pts.iter().fold(([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]), |(mut lo, mut hi), p| {
            lo[0] = lo[0].min(p[0]);
            lo[1] = lo[1].min(p[1]);
            hi[0] = hi[0].max(p[0]);
            hi[1] = hi[1].max(p[1]);
            (lo, hi)
        })
    };
    let border_pts: Vec<[f32; 2]> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { pts, color, width, .. } if *color == border && (*width - 2.0).abs() < 1e-3 => Some(pts.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!border_pts.is_empty(), "the border follows the original area outline");
    let core = prims
        .iter()
        .find_map(|p| match p {
            Prim::Polygon { pts, fill, stroke: None, .. } if *fill == series_color => Some(pts.clone()),
            _ => None,
        })
        .expect("inset core fill");
    let (blo, bhi) = bbox(&border_pts);
    let (clo, chi) = bbox(&core);
    assert!(
        clo[0] > blo[0] + 2.0 && chi[0] < bhi[0] - 2.0,
        "the core is inset inside the original outline border: border {blo:?}..{bhi:?}, core {clo:?}..{chi:?}"
    );
    assert!(
        !prims.iter().any(|p| matches!(p, Prim::Polygon { fill, stroke: Some(_), .. } if *fill == series_color)),
        "the later style pass does not put the border on the inset core"
    );
}
