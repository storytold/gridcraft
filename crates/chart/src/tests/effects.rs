//! Render-level coverage for the modelled effects (see `render::effects`).

use gridcraft_model::{Chart, ChartEffects, ChartGlow, ChartSeriesFormat, ChartShadow, ChartSoftEdge};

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
