//! Render-level coverage for the modelled effects (see `render::effects`).

use gridcraft_model::{Chart, ChartEffects, ChartGlow, ChartReflection, ChartSeriesFormat, ChartShadow, ChartSoftEdge};

use super::{ApproxMeasure, ChartKind, Prim, chart, render, sample};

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
    let before = rendered(&plain, kind);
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
    let after = rendered(&with, kind);
    assert!(after.len() > before.len(), "shadow copies were added");
    let shadow = |p: &Prim| matches!(p, Prim::Rect { fill: Some([0, 0, 255, 102]), .. });
    assert!(after.iter().any(shadow), "40% blue bar shadow");
}

#[test]
fn glow_adds_more_than_two_rings() {
    let kind = ChartKind::ColumnClustered;
    let plain = chart(kind);
    let before = rendered(&plain, kind);
    let mut with = plain.clone();
    with.format.chart_area.effects.glow = Some(ChartGlow { color: Some([0, 128, 0, 255]), alpha: Some(100), radius: Some(8.0) });
    let after = rendered(&with, kind);
    assert!(after.len() >= before.len() + 3, "a glow is a fan of outlines: {} vs {}", after.len(), before.len());
    let rings = after.iter().filter(|p| matches!(p, Prim::Rect { stroke: Some(([0, 128, 0, _], _)), fill: None, .. })).count();
    assert!(rings > 2, "rings: {rings}");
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
    let bar = prims.iter().position(|p| matches!(p, Prim::Rect { fill: Some([20, 96, 130, 255]), .. })).expect("the first opaque bar");
    let after = &prims[bar + 1..];
    assert!(
        after.iter().any(|p| matches!(p, Prim::Polygon { fill: [0, 0, 0, a], .. } if *a > 0)),
        "the inner-shadow ring is painted after the opaque fill"
    );
    assert!(
        after.iter().any(|p| matches!(p, Prim::Polygon { fill: [20, 96, 130, a], .. } if *a > 0 && *a < 255)),
        "the soft-edge bands are alpha overlays after the opaque fill"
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
