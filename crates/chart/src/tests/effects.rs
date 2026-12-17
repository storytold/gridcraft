//! Render-level coverage for the modelled effects (see `render::effects`).

use gridcraft_model::{Chart, ChartEffects, ChartGlow, ChartReflection, ChartSeriesFormat, ChartShadow, ChartSoftEdge, ChartTextFormat};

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
    let color = sample(kind).series[0].color;
    let bar_i = after
        .iter()
        .position(|p| matches!(p, Prim::Rect { x, y, w, h, fill: Some(f), .. } if *f == [color[0], color[1], color[2], 255] && *w > 10.0 && *h > 10.0 && *x > 40.0 && *y > 40.0))
        .expect("a plot-area bar is painted");
    let shadow_i = after.iter().position(shadow).expect("the shadow is painted");
    assert!(shadow_i < bar_i, "the shadow copy precedes the bar it offsets");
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

/// An opaque solid bar with a soft edge must fade into the background near its boundary. Previously
/// the full opaque bar was painted and translucent copies of the same colour were painted over
/// it, which source-over left unchanged.
#[test]
fn soft_edge_feathers_an_opaque_bar_into_the_background() {
    let kind = ChartKind::ColumnClustered;
    let mut with = chart(kind);
    with.format.series.insert(
        0,
        ChartSeriesFormat { effects: ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() }, ..Default::default() },
    );
    let plain = rendered(&chart(kind), kind);
    let bar = plain
        .iter()
        .find_map(|p| match p {
            Prim::Rect { x, y, w, h, fill: Some([20, 96, 130, 255]), .. } if *w > 10.0 && *h > 10.0 && *x > 40.0 && *y > 40.0 => {
                Some((*x, *y, *w, *h))
            }
            _ => None,
        })
        .expect("a plain bar");
    let prims = rendered(&with, kind);
    let interior = prims
        .iter()
        .find_map(|p| match p {
            Prim::Rect { x, y, w, h, fill: Some([20, 96, 130, 255]), .. }
                if (*x - (bar.0 + 4.0)).abs() < 0.01
                    && (*y - (bar.1 + 4.0)).abs() < 0.01
                    && (*w - (bar.2 - 8.0)).abs() < 0.01
                    && (*h - (bar.3 - 8.0)).abs() < 0.01 =>
            {
                Some((*x, *y, *w, *h))
            }
            _ => None,
        })
        .expect("a feathered bar interior");
    let (w, h) = (480u32, 320u32);
    let img = crate::rasterize(&prims, w, h, [255, 255, 255, 255]);
    let px = |x: f32, y: f32| {
        let i = ((y as u32 * w + x as u32) * 4) as usize;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    };
    let radius = 4.0;
    let edge = px(interior.0 - radius + 0.5, interior.1 + interior.3 / 2.0);
    assert_ne!(edge, [20, 96, 130, 255], "the edge is feathered, not the opaque fill");
    assert_ne!(edge, [255, 255, 255, 255], "and not blank");
    assert!(edge[0] > 20 && edge[2] > 130, "the outer band blends with the background: {edge:?}");
    assert_eq!(px(interior.0 + interior.2 / 2.0, interior.1 + interior.3 / 2.0), [20, 96, 130, 255], "the interior stays opaque");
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

#[test]
fn wedge_effects_split_the_slice_at_twelve_oclock() {
    let kind = ChartKind::Pie;
    let mut c = chart(kind);
    c.first_slice_angle = 30;
    c.format.series.insert(
        0,
        ChartSeriesFormat {
            effects: ChartEffects {
                outer_shadow: Some(ChartShadow { distance: Some(3.0), direction: Some(45.0), color: Some([255, 0, 0, 255]), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let prims = rendered(&c, kind);
    let tau = std::f32::consts::TAU;
    let wedges: Vec<(f32, f32)> = prims
        .iter()
        .filter_map(|p| match p {
            Prim::Wedge { a0, a1, .. } => Some((*a0, *a1)),
            _ => None,
        })
        .collect();
    assert!(!wedges.is_empty(), "the pie draws wedges");
    for (a0, a1) in wedges {
        assert!((0.0..=tau + 0.001).contains(&a0) && (0.0..=tau + 0.001).contains(&a1), "a wedge must not wrap: {a0}..{a1}");
    }
}
