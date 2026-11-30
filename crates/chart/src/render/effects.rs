//! DrawingML effects approximated with primitives drawn *behind* the shape they belong to.
//!
//! The primitive list has no filters, masks or even-odd multi-contour fills, so every effect is
//! approximated by a small number of offset/expanded/inset copies:
//!
//! - **Outer shadow** — the shape copied at its direction/distance offset. A non-zero blur adds
//!   [`OUTER_SHADOW_LAYERS`] outward-growing copies with fading alpha (an approximation of the
//!   Gaussian falloff, not the falloff itself).
//! - **Inner shadow** — a ring of quads between the shape's boundary and an inward copy, drawn
//!   only for rectangles and polygons. Because the ring is part of the backdrop group it is covered
//!   by an opaque fill: it shows through translucent fills only.
//! - **Glow** — [`GLOW_RINGS`] outlines grown by `radius × k / rings` with decreasing alpha.
//! - **Soft edge** — [`SOFT_EDGE_LAYERS`] inset copies of the fill with decreasing alpha. Like the
//!   inner shadow it sits behind the fill and is therefore covered by an opaque one.
//! - **Reflection** — mirrored strips below a rectangle, fading from `start_alpha` to `end_alpha`.
//!   Only rectangles are supported; the mirrored copy is flat (one colour per strip) because a
//!   primitive carries a single fill.
//! - **Blur** — skipped: no primitive can filter the shapes already emitted (or the shape's edge)
//!   without a raster pass. Documented and ignored.
//!
//! Also ignored, with reason:
//! - `align` and `rotate_with_shape` on shadows: primitives carry no transform, so the shadow is
//!   always the unrotated copy offset along `direction`.
//! - The direction of a reflection (`direction`, `rotate_with_shape`), `size_x`, `blur`,
//!   `start_pos`, `end_pos`: the approximation is a straight downward mirror at full width.
//! - Wedge (pie/doughnut) inner shadows and soft edges: a wedge has no polygon ring that could be
//!   inset without a clip path; its glow is stroked along both arcs and the two radial edges.
//! - Text: [`Prim::Text`](crate::Prim) carries one colour, so text effects cannot be drawn.
//! - Series effects cover the shapes a series fills — columns/bars, area strips and pie/doughnut
//!   wedges. Line series, point markers, funnel/treemap shapes and legend swatches have no effects
//!   draw site and render unchanged.
//!
//! A primitive's colour is straight (non-premultiplied) RGBA, so alpha is simply scaled.
//! All lengths are chart points and angles are degrees clockwise from 3 o'clock, as in the model.

use gridcraft_model::{ChartEffects, ChartGlow, ChartReflection, ChartShadow, ChartSoftEdge};

use super::{Prim, Rgba};

/// Outward copies that approximate an outer shadow's blur (the spec allows 3–6).
const OUTER_SHADOW_LAYERS: usize = 4;
/// Outlines that approximate a glow.
const GLOW_RINGS: usize = 4;
/// Inset copies that approximate a soft edge.
const SOFT_EDGE_LAYERS: usize = 3;
/// Horizontal strips a reflected rectangle is split into, so alpha can fade.
const REFLECTION_SLICES: usize = 8;
/// A fully transparent fill for outlined copies.
const CLEAR: Rgba = [0, 0, 0, 0];
const BLACK: Rgba = [0, 0, 0, 255];

/// The geometry an effect is painted behind. Rounded corners are not modelled: every draw site
/// this module serves uses square-edged rectangles.
#[derive(Clone, Copy, Debug)]
pub(super) enum Shape<'a> {
    Rect { x: f32, y: f32, w: f32, h: f32 },
    Polygon(&'a [[f32; 2]]),
    Wedge { cx: f32, cy: f32, r_outer: f32, r_inner: f32, a0: f32, a1: f32 },
}

/// The primitives to paint behind `shape`. Empty (and allocation-free) when `effects` is default,
/// which keeps the no-effect output byte-identical to a renderer without effects.
///
/// `fill` is the shape's effective fill (the gradient's midpoint for a gradient surface); only
/// effects that default to the shape's colour use it — the glow when it has no explicit colour and
/// the reflection.
pub(super) fn backdrop(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects) -> Vec<Prim> {
    if effects.is_default() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(spec) = &effects.outer_shadow {
        outer_shadow(shape, spec, &mut out);
    }
    if let Some(spec) = &effects.reflection {
        reflection(shape, fill, spec, &mut out);
    }
    if let Some(spec) = &effects.glow {
        glow(shape, fill, spec, &mut out);
    }
    if let Some(spec) = &effects.soft_edge {
        soft_edge(shape, fill, spec, &mut out);
    }
    if let Some(spec) = &effects.inner_shadow {
        inner_shadow(shape, spec, &mut out);
    }
    // `effects.blur` is intentionally skipped: see the module documentation.
    out
}

/// `color` with its alpha multiplied by `opacity` (0–1); `None` when fully transparent.
fn tint(color: Rgba, opacity: f32) -> Option<Rgba> {
    if !opacity.is_finite() || opacity <= 0.0 {
        return None;
    }
    let alpha = (color[3] as f32 * opacity.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
    (alpha > 0).then_some([color[0], color[1], color[2], alpha])
}

/// An optional percent value (0–100) as a fraction; absent or out-of-range values clamp.
fn percent(value: Option<u8>) -> f32 {
    value.unwrap_or(100).min(100) as f32 / 100.0
}

/// A finite, non-negative length.
fn length(value: Option<f32>) -> f32 {
    value.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0)
}

/// The shape grown by `grow` points on every side, at the given color.
fn grown(shape: &Shape<'_>, grow: f32, color: Rgba) -> Option<Prim> {
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let (w, h) = (w + 2.0 * grow, h + 2.0 * grow);
            (w > 0.0 && h > 0.0).then_some(Prim::Rect { x: x - grow, y: y - grow, w, h, fill: Some(color), stroke: None, radius: 0.0 })
        }
        Shape::Polygon(pts) => {
            let pts = inflate(pts, grow);
            (pts.len() >= 3).then_some(Prim::Polygon { pts, fill: color, stroke: None })
        }
        Shape::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
            let outer = r_outer + grow;
            (outer > 0.0).then_some(Prim::Wedge { cx, cy, r_outer: outer, r_inner: r_inner.clamp(0.0, outer), a0, a1, fill: color, stroke: None })
        }
    }
}

/// The same shape translated by `(dx, dy)`.
fn shifted(prim: Prim, dx: f32, dy: f32) -> Prim {
    match prim {
        Prim::Rect { x, y, w, h, fill, stroke, radius } => Prim::Rect { x: x + dx, y: y + dy, w, h, fill, stroke, radius },
        Prim::Polygon { pts, fill, stroke } => Prim::Polygon { pts: pts.into_iter().map(|p| [p[0] + dx, p[1] + dy]).collect(), fill, stroke },
        Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
            Prim::Wedge { cx: cx + dx, cy: cy + dy, r_outer, r_inner, a0, a1, fill, stroke }
        }
        other => other,
    }
}

/// The shape's outline grown by `grow` points, stroked `width` points wide.
fn outline(shape: &Shape<'_>, grow: f32, color: Rgba, width: f32) -> Option<Prim> {
    let stroke = Some((color, width));
    match *shape {
        Shape::Rect { x, y, w, h } => {
            Some(Prim::Rect { x: x - grow, y: y - grow, w: w + 2.0 * grow, h: h + 2.0 * grow, fill: None, stroke, radius: 0.0 })
        }
        Shape::Polygon(pts) => {
            let pts = inflate(pts, grow);
            (pts.len() >= 3).then_some(Prim::Polygon { pts, fill: CLEAR, stroke })
        }
        Shape::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
            let outer = r_outer + grow;
            (outer > 0.0).then_some(Prim::Wedge { cx, cy, r_outer: outer, r_inner: r_inner.clamp(0.0, outer), a0, a1, fill: CLEAR, stroke })
        }
    }
}

/// Pushes each point `grow` points away from the polygon's centroid and returns the result.
/// A zero-area polygon is returned unchanged (there is no direction to grow along).
fn inflate(pts: &[[f32; 2]], grow: f32) -> Vec<[f32; 2]> {
    if grow <= 0.0 || pts.is_empty() {
        return pts.to_vec();
    }
    let n = pts.len() as f32;
    let cx = pts.iter().map(|p| p[0]).sum::<f32>() / n;
    let cy = pts.iter().map(|p| p[1]).sum::<f32>() / n;
    pts.iter()
        .map(|p| {
            let (vx, vy) = (p[0] - cx, p[1] - cy);
            let len = (vx * vx + vy * vy).sqrt();
            if len > 1e-3 { [p[0] + vx / len * grow, p[1] + vy / len * grow] } else { *p }
        })
        .collect()
}

/// Pushes the shape's points `inset` points towards its centroid (the inverse of [`inflate`]).
fn deflate(pts: &[[f32; 2]], inset: f32) -> Vec<[f32; 2]> {
    if inset <= 0.0 || pts.is_empty() {
        return pts.to_vec();
    }
    let n = pts.len() as f32;
    let cx = pts.iter().map(|p| p[0]).sum::<f32>() / n;
    let cy = pts.iter().map(|p| p[1]).sum::<f32>() / n;
    pts.iter()
        .map(|p| {
            let (vx, vy) = (p[0] - cx, p[1] - cy);
            let len = (vx * vx + vy * vy).sqrt();
            if len > 1e-3 {
                let step = inset.min(len);
                [p[0] - vx / len * step, p[1] - vy / len * step]
            } else {
                *p
            }
        })
        .collect()
}

/// The offset and blur of an outer shadow, in chart points.
struct ShadowOffset {
    dx: f32,
    dy: f32,
    blur: f32,
}

/// DrawingML's `direction` is degrees clockwise from 3 o'clock; y grows down, so this is the
/// usual screen-space rotation.
fn shadow_offset(shadow: &ChartShadow) -> ShadowOffset {
    let distance = length(shadow.distance);
    let degrees = shadow.direction.filter(|v| v.is_finite()).unwrap_or(0.0).to_radians();
    ShadowOffset { dx: distance * degrees.cos(), dy: distance * degrees.sin(), blur: length(shadow.blur) }
}

/// An outer shadow: one offset copy, or a fan of expanding copies when it has a blur radius.
fn outer_shadow(shape: &Shape<'_>, shadow: &ChartShadow, out: &mut Vec<Prim>) {
    let color = shadow.color.unwrap_or(BLACK);
    let opacity = percent(shadow.alpha);
    let ShadowOffset { dx, dy, blur } = shadow_offset(shadow);
    if opacity <= 0.0 || (dx == 0.0 && dy == 0.0 && blur <= 0.0) {
        return;
    }
    let layers = if blur > 0.0 { OUTER_SHADOW_LAYERS } else { 1 };
    // Outermost (largest, faintest) first, so the copies build up towards the shape. A single
    // unblurred copy keeps the requested opacity; blurred copies share it across the fan.
    for i in (1..=layers).rev() {
        let level = (layers + 1 - i) as f32;
        let grow = blur * i as f32 / layers as f32;
        let layer_opacity = if layers == 1 { opacity } else { opacity * level / (layers + 1) as f32 };
        if let Some(copy) = grown(shape, grow, color).and_then(|p| tinted(p, color, layer_opacity)) {
            out.push(shifted(copy, dx, dy));
        }
    }
}

/// Applies `tint` to the fill of a copy produced by [`grown`]; `None` when fully transparent.
fn tinted(prim: Prim, color: Rgba, opacity: f32) -> Option<Prim> {
    let color = tint(color, opacity)?;
    let mut prim = prim;
    match &mut prim {
        Prim::Rect { fill, .. } => *fill = Some(color),
        Prim::Polygon { fill, .. } | Prim::Wedge { fill, .. } => *fill = color,
        _ => {}
    }
    Some(prim)
}

/// A glow: expanding outlines with decreasing alpha, painted from the outermost inwards.
fn glow(shape: &Shape<'_>, fill: Rgba, glow: &ChartGlow, out: &mut Vec<Prim>) {
    let radius = length(glow.radius);
    if radius <= 0.0 {
        return;
    }
    let color = glow.color.unwrap_or(fill);
    let opacity = percent(glow.alpha);
    if opacity <= 0.0 {
        return;
    }
    let width = (radius / GLOW_RINGS as f32).max(0.5);
    for ring in (1..=GLOW_RINGS).rev() {
        let grow = radius * ring as f32 / GLOW_RINGS as f32;
        // The outermost ring is faintest; the innermost keeps most of the requested opacity.
        let level = (GLOW_RINGS + 1 - ring) as f32 / (GLOW_RINGS + 1) as f32;
        if let Some(color) = tint(color, opacity * level)
            && let Some(prim) = outline(shape, grow, color, width)
        {
            out.push(prim);
        }
    }
}

/// A soft edge: inset copies of the fill, deepest first, with alpha fading towards the boundary.
fn soft_edge(shape: &Shape<'_>, fill: Rgba, soft: &ChartSoftEdge, out: &mut Vec<Prim>) {
    let radius = length(Some(soft.radius));
    if radius <= 0.0 {
        return;
    }
    for layer in (1..=SOFT_EDGE_LAYERS).rev() {
        let inset = radius * layer as f32 / SOFT_EDGE_LAYERS as f32;
        let level = layer as f32 / (SOFT_EDGE_LAYERS + 1) as f32;
        let Some(color) = tint(fill, level) else { continue };
        if let Some(prim) = inset_copy(shape, inset, color) {
            out.push(prim);
        }
    }
}

/// The shape shrunk by `inset` points on every side, filled with `color`.
fn inset_copy(shape: &Shape<'_>, inset: f32, color: Rgba) -> Option<Prim> {
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let (w, h) = (w - 2.0 * inset, h - 2.0 * inset);
            (w > 0.0 && h > 0.0).then_some(Prim::Rect { x: x + inset, y: y + inset, w, h, fill: Some(color), stroke: None, radius: 0.0 })
        }
        Shape::Polygon(pts) => {
            let pts = deflate(pts, inset);
            (pts.len() >= 3).then_some(Prim::Polygon { pts, fill: color, stroke: None })
        }
        Shape::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
            let outer = r_outer - inset;
            let inner = r_inner + inset;
            (outer > inner).then_some(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0, a1, fill: color, stroke: None })
        }
    }
}

/// An inner shadow approximated as a ring of quads along the shape's edges. Only rectangles and
/// polygons have an edge ring; wedges skip it. `blur` (or, when absent, `distance`) sets the ring's
/// thickness; a symmetric ring ignores `direction`.
fn inner_shadow(shape: &Shape<'_>, shadow: &ChartShadow, out: &mut Vec<Prim>) {
    let color = shadow.color.unwrap_or(BLACK);
    let Some(color) = tint(color, percent(shadow.alpha)) else { return };
    let thickness = length(shadow.blur).max(length(shadow.distance));
    if thickness <= 0.0 {
        return;
    }
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let d = thickness.min(w / 2.0).min(h / 2.0);
            if d <= 0.0 {
                return;
            }
            let ring = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
            let inner = [[x + d, y + d], [x + w - d, y + d], [x + w - d, y + h - d], [x + d, y + h - d]];
            edge_quads(&ring, &inner, color, out);
        }
        Shape::Polygon(pts) => {
            if pts.len() < 3 {
                return;
            }
            let inner = deflate(pts, thickness);
            edge_quads(pts, &inner, color, out);
        }
        Shape::Wedge { .. } => {}
    }
}

/// Emits one quad per edge between an outer and an inner polygon.
fn edge_quads(outer: &[[f32; 2]], inner: &[[f32; 2]], color: Rgba, out: &mut Vec<Prim>) {
    if outer.len() != inner.len() || outer.len() < 3 {
        return;
    }
    for i in 0..outer.len() {
        let j = (i + 1) % outer.len();
        let quad = vec![outer[i], outer[j], inner[j], inner[i]];
        out.push(Prim::Polygon { pts: quad, fill: color, stroke: None });
    }
}

/// A mirrored rectangle: horizontal strips below it, fading from `start_alpha` to `end_alpha`.
/// The mirror is flat (each strip carries one colour) and points down, as documented.
fn reflection(shape: &Shape<'_>, fill: Rgba, reflection: &ChartReflection, out: &mut Vec<Prim>) {
    let Shape::Rect { x, y, w, h } = *shape else { return };
    let size_y = reflection.size_y.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 });
    let height = h * size_y;
    if !(height > 0.0 && w > 0.0) {
        return;
    }
    let start = reflection.start_alpha.unwrap_or(100).min(100) as f32 / 100.0;
    let end = reflection.end_alpha.unwrap_or(0).min(100) as f32 / 100.0;
    let distance = length(reflection.distance);
    let slice = height / REFLECTION_SLICES as f32;
    for i in 0..REFLECTION_SLICES {
        let t = (i as f32 + 0.5) / REFLECTION_SLICES as f32;
        let opacity = start + (end - start) * t;
        let Some(color) = tint(fill, opacity) else { continue };
        out.push(Prim::Rect { x, y: y + h + distance + i as f32 * slice, w, h: slice, fill: Some(color), stroke: None, radius: 0.0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_model::ChartEffects;

    fn rect() -> Shape<'static> {
        Shape::Rect { x: 10.0, y: 20.0, w: 40.0, h: 30.0 }
    }

    fn prims(effects: &ChartEffects) -> Vec<Prim> {
        backdrop(&rect(), [0x15, 0x60, 0x82, 0xFF], effects)
    }

    fn rect_prim(p: &Prim) -> Option<(f32, f32, f32, f32, Rgba)> {
        match *p {
            Prim::Rect { x, y, w, h, fill: Some(fill), .. } => Some((x, y, w, h, fill)),
            _ => None,
        }
    }

    #[test]
    fn default_effects_emit_nothing() {
        assert!(prims(&ChartEffects::default()).is_empty());
    }

    #[test]
    fn outer_shadow_is_an_offset_copy_behind_the_shape() {
        let effects = ChartEffects {
            outer_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                alpha: Some(40),
                distance: Some(5.0),
                direction: Some(0.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), 1, "no blur means one copy: {out:?}");
        let (x, y, w, h, fill) = rect_prim(&out[0]).expect("a rect copy");
        assert!((x - 15.0).abs() < 0.01 && (y - 20.0).abs() < 0.01, "offset right by 5: {x},{y}");
        assert!((w - 40.0).abs() < 0.01 && (h - 30.0).abs() < 0.01);
        assert_eq!(fill, [0, 0, 0, 102], "40% black");
    }

    #[test]
    fn shadow_blur_grows_the_copy_outwards() {
        let effects = ChartEffects {
            outer_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                alpha: Some(100),
                distance: Some(2.0),
                direction: Some(90.0),
                blur: Some(8.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), OUTER_SHADOW_LAYERS);
        let widths: Vec<f32> = out.iter().filter_map(|p| rect_prim(p).map(|(_, _, w, _, _)| w)).collect();
        assert_eq!(widths.len(), OUTER_SHADOW_LAYERS);
        assert!(widths[0] > widths[1] && widths[1] > widths[2] && widths[2] > widths[3], "outermost first: {widths:?}");
        let alphas: Vec<u8> = out.iter().filter_map(|p| rect_prim(p).map(|(_, _, _, _, c)| c[3])).collect();
        assert!(alphas[0] < alphas[3], "the outermost copy is the faintest: {alphas:?}");
        // Direction 90° points down: the outermost copy starts one grow above the shifted top.
        let (_, y, w, _, _) = rect_prim(&out[0]).expect("a rect copy");
        let grow = (w - 40.0) / 2.0;
        assert!((y - (20.0 - grow + 2.0)).abs() < 0.01, "offset downwards: {y} (grow {grow})");
    }

    #[test]
    fn glow_adds_several_outlines() {
        let effects =
            ChartEffects { glow: Some(ChartGlow { color: Some([255, 0, 0, 255]), alpha: Some(50), radius: Some(6.0) }), ..Default::default() };
        let out = prims(&effects);
        assert!(out.len() > 2, "a glow is a fan of rings: {out:?}");
        for p in &out {
            assert!(matches!(p, Prim::Rect { stroke: Some(_), fill: None, .. }), "outline: {p:?}");
        }
    }

    #[test]
    fn zero_radius_glow_and_soft_edge_are_no_ops() {
        let effects = ChartEffects {
            glow: Some(ChartGlow { radius: Some(0.0), ..Default::default() }),
            soft_edge: Some(ChartSoftEdge { radius: 0.0 }),
            ..Default::default()
        };
        assert!(prims(&effects).is_empty());
    }

    #[test]
    fn soft_edge_insets_the_fill() {
        let effects = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        let out = prims(&effects);
        assert_eq!(out.len(), SOFT_EDGE_LAYERS);
        for p in &out {
            let (x, y, w, h, _) = rect_prim(p).expect("a filled rect");
            assert!(x > 10.0 && y > 20.0 && w < 40.0 && h < 30.0, "inset: {p:?}");
        }
    }

    #[test]
    fn inner_shadow_ring_is_four_quads() {
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(60), blur: Some(3.0), ..Default::default() }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), 4);
        for p in &out {
            assert!(matches!(p, Prim::Polygon { pts, .. } if pts.len() == 4), "edge quad: {p:?}");
        }
    }

    #[test]
    fn reflection_mirrors_only_rectangles() {
        let effects = ChartEffects {
            reflection: Some(ChartReflection { distance: Some(2.0), size_y: Some(50.0), ..Default::default() }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), REFLECTION_SLICES);
        let (_, y, _, h, _) = rect_prim(&out[0]).expect("a rect strip");
        assert!((y - 52.0).abs() < 0.01 && (h - 30.0 * 0.5 / REFLECTION_SLICES as f32).abs() < 0.01, "{y},{h}");
        let poly = Shape::Polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]);
        assert!(backdrop(&poly, [0, 0, 0, 255], &effects).is_empty());
    }

    #[test]
    fn blur_is_skipped() {
        let effects = ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 5.0 }), ..Default::default() };
        assert!(prims(&effects).is_empty());
    }
}
