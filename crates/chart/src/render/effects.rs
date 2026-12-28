//! DrawingML effects approximated with primitives, split into a backdrop and an overlay.
//!
//! The primitive list has no filters, masks or even-odd multi-contour fills, so every effect is
//! approximated by a small number of offset/expanded/inset copies. Effects that belong outside or
//! below the shape ([`backdrop`]) are emitted first; effects that must remain visible over an
//! opaque fill ([`overlay`]) are emitted after the fill:
//!
//! - **Outer shadow** — the shape copied at its direction/distance offset. A non-zero blur adds
//!   [`BLUR_LAYERS`] outward-growing copies. Their alphas follow a Gaussian kernel
//!   `exp(-r² / (2σ²))` (with `σ = blur / 2`) normalized to sum to the requested opacity.
//!   This is a multi-layer approximation of the falloff, not a raster Gaussian.
//! - **Inner shadow** — a ring of quads between the shape's boundary and an inward copy, drawn
//!   *over* the fill with alpha so an opaque fill cannot hide it. Rectangles and polygons only.
//! - **Glow** — [`BLUR_LAYERS`] outlines grown by `radius × k / layers`, weighted by the same
//!   Gaussian kernel in place of a raster glow.
//! - **Soft edge** — [`SOFT_EDGE_LAYERS`] inset bands inside the boundary: a solid interior inset
//!   by the radius with bands fading to transparent towards the edge, so an opaque fill actually
//!   feathers into its background. Rectangles and polygons only; other fills keep the inset bands
//!   as an overlay.
//! - **Reflection** — mirrored strips below the shape, fading from `start_alpha` to `end_alpha`.
//!   Rectangles keep flat horizontal strips. Polygons and wedges are mirrored across their bottom
//!   edge and clipped into strips with Sutherland–Hodgman, so each strip is one multi-point
//!   polygon carrying a single fill.
//! - **Blur** — skipped: no primitive can filter the shapes already emitted (or the shape's edge)
//!   without a raster pass. Documented and ignored. (An outer shadow's/glow's `blur` is the
//!   Gaussian-weighted layer stack above.)
//!
//! Also ignored, with reason:
//! - `align` and `rotate_with_shape` on shadows: primitives carry no transform, so the shadow is
//!   always the unrotated copy offset along `direction`.
//! - Text inner shadow, soft edge, blur and reflection: glyphs have no polygon outline to inset,
//!   feather or mirror, and no primitive can filter already-emitted text, so these are skipped.
//!   A text shadow's `blur` is the Gaussian-weighted copy fan below.
//! - The direction of a reflection (`direction`, `rotate_with_shape`), `size_x`, `blur`,
//!   `start_pos`, `end_pos`: the approximation is a straight downward mirror at full width.
//! - Wedge (pie/doughnut) inner shadows and soft edges: a wedge has no polygon ring that could be
//!   inset without a clip path; its glow is stroked along both arcs and the two radial edges.
//!   Reflections do support wedges through a polygonal outline.
//! - **Text** effects are a stack of offset copies of the same [`Prim::Text`](crate::Prim) drawn
//!   behind the real one (see [`text_effects`]): the outer shadow as copies offset by
//!   `direction`/`distance` (a Gaussian-weighted fan along `direction` when it has a blur), and the
//!   glow as copies around a circle at `radius`. A text gradient keeps its solid colour: the
//!   primitive holds one colour per copy.
//! - Series effects cover the shapes a series fills — columns/bars, area strips and pie/doughnut
//!   wedges. Line series, point markers, funnel/treemap shapes and legend swatches have no effects
//!   draw site and render unchanged.
//!
//! A primitive's colour is straight (non-premultiplied) RGBA, so alpha is simply scaled.
//! All lengths are chart points and angles are degrees clockwise from 3 o'clock, as in the model.

use gridcraft_model::{ChartEffects, ChartGlow, ChartReflection, ChartShadow, ChartSoftEdge};

use super::{Prim, Rgba, TAU};

/// Layers in the Gaussian-weighted stack that approximates a blur (outer shadow and glow).
const BLUR_LAYERS: usize = 8;
/// Inset bands that approximate a soft edge.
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

/// The primitives to paint behind `shape`. Empty (and allocation-free) when no backdrop effect is
/// set, which keeps the no-effect output byte-identical to a renderer without effects.
///
/// `fill` is the shape's effective fill (the gradient's midpoint for a gradient surface); effects
/// that default to the shape's colour use it — the glow when it has no explicit colour and the
/// reflection.
pub(super) fn backdrop(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects) -> Vec<Prim> {
    if effects.outer_shadow.is_none() && effects.reflection.is_none() && effects.glow.is_none() {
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
    // `effects.blur` is intentionally skipped: see the module documentation.
    out
}

/// The primitives to paint *over* `shape`'s fill. Inner shadows and soft edges are alpha overlays;
/// emitting them after the fill is what makes them visible over an opaque one. Empty (and
/// allocation-free) when neither effect is set. Callers that replaced an opaque solid fill with
/// [`feathered_fill`] use [`overlay_feathered`] instead, so the soft edge is not drawn twice.
pub(super) fn overlay(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects) -> Vec<Prim> {
    if effects.soft_edge.is_none() && effects.inner_shadow.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(spec) = &effects.soft_edge {
        soft_edge(shape, fill, spec, &mut out);
    }
    if let Some(spec) = &effects.inner_shadow {
        inner_shadow(shape, spec, &mut out);
    }
    out
}

/// The overlay left after [`feathered_fill`] already emitted a soft-edged fill: only the inner
/// shadow is still an overlay.
pub(super) fn overlay_feathered(shape: &Shape<'_>, effects: &ChartEffects) -> Vec<Prim> {
    let Some(spec) = &effects.inner_shadow else { return Vec::new() };
    let mut out = Vec::new();
    inner_shadow(shape, spec, &mut out);
    out
}

/// A solid fill with a soft edge: the interior inset by the radius at full fill alpha, then bands
/// fading towards the boundary. `None` when no positive radius applies or the shape cannot be
/// inset (a wedge), so the caller keeps its normal fill and overlay.
pub(super) fn feathered_fill(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects) -> Option<Vec<Prim>> {
    let radius = fitted_radius(shape, length(effects.soft_edge.as_ref().map(|edge| edge.radius)));
    if radius <= 0.0 || matches!(shape, Shape::Wedge { .. }) {
        return None;
    }
    let mut out = Vec::new();
    if let Some(interior) = inset_outline(shape, radius) {
        match *shape {
            Shape::Rect { x, y, w, h } => {
                let (w, h) = (w - 2.0 * radius, h - 2.0 * radius);
                if w > 0.0 && h > 0.0 {
                    out.push(Prim::Rect { x: x + radius, y: y + radius, w, h, fill: Some(fill), stroke: None, radius: 0.0 });
                }
            }
            Shape::Polygon(_) if interior.len() >= 3 => out.push(Prim::Polygon { pts: interior, fill, stroke: None }),
            _ => {}
        }
    }
    let band = radius / SOFT_EDGE_LAYERS as f32;
    for layer in 0..SOFT_EDGE_LAYERS {
        let outer = band * layer as f32;
        let inner = band * (layer + 1) as f32;
        let (Some(outer_pts), Some(inner_pts)) = (inset_outline(shape, outer), inset_outline(shape, inner)) else {
            continue;
        };
        // Fade towards the boundary: the band touching the boundary is faintest and the band
        // next to the solid interior is strongest.
        let level = (layer + 1) as f32 / (SOFT_EDGE_LAYERS + 1) as f32;
        let Some(color) = tint(fill, level) else { continue };
        edge_quads(&outer_pts, &inner_pts, color, &mut out);
    }
    // Never report a replacement with nothing to paint: callers use `Some` to omit the original
    // fill, which would make a narrow shape disappear.
    (!out.is_empty()).then_some(out)
}

/// The soft-edge radius fitted to the shape's available dimensions: half the smaller side of a
/// rectangle, or the nearest vertex's distance to a polygon's centroid. A larger radius would
/// collapse every contour and leave no visible bands.
fn fitted_radius(shape: &Shape<'_>, radius: f32) -> f32 {
    if radius <= 0.0 || !radius.is_finite() {
        return 0.0;
    }
    let limit = match *shape {
        Shape::Rect { w, h, .. } => (w.min(h) / 2.0).max(0.0),
        Shape::Polygon(pts) if pts.len() >= 3 => {
            let n = pts.len() as f32;
            let cx = pts.iter().map(|p| p[0]).sum::<f32>() / n;
            let cy = pts.iter().map(|p| p[1]).sum::<f32>() / n;
            pts.iter().map(|p| ((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt()).fold(f32::INFINITY, f32::min)
        }
        _ => 0.0,
    };
    if limit.is_finite() { radius.min(limit) } else { 0.0 }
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

/// Emits the shape grown by `grow` points on every side, at the given color.
///
/// A wedge that crosses 12 o'clock is emitted as two wedges: its `a1` would exceed `TAU`, and
/// the rasteriser draws the unwrapped sector over its neighbours.
fn grown(shape: &Shape<'_>, grow: f32, color: Rgba, emit: &mut dyn FnMut(Prim)) {
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let (w, h) = (w + 2.0 * grow, h + 2.0 * grow);
            if w > 0.0 && h > 0.0 {
                emit(Prim::Rect { x: x - grow, y: y - grow, w, h, fill: Some(color), stroke: None, radius: 0.0 });
            }
        }
        Shape::Polygon(pts) => {
            let pts = inflate(pts, grow);
            if pts.len() >= 3 {
                emit(Prim::Polygon { pts, fill: color, stroke: None });
            }
        }
        Shape::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
            let outer = r_outer + grow;
            if outer > 0.0 {
                let inner = r_inner.clamp(0.0, outer);
                let wedge = |a0, a1| Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0, a1, fill: color, stroke: None };
                if a1 <= TAU {
                    emit(wedge(a0, a1));
                } else {
                    emit(wedge(a0, TAU));
                    emit(wedge(0.0, a1 - TAU));
                }
            }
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

/// Emits the shape's outline grown by `grow` points, stroked `width` points wide. A wedge is
/// stroked as one complete sector, including slices that cross 12 o'clock.
fn outline(shape: &Shape<'_>, grow: f32, color: Rgba, width: f32, emit: &mut dyn FnMut(Prim)) {
    let stroke = Some((color, width));
    match *shape {
        Shape::Rect { x, y, w, h } => {
            emit(Prim::Rect { x: x - grow, y: y - grow, w: w + 2.0 * grow, h: h + 2.0 * grow, fill: None, stroke, radius: 0.0 });
        }
        Shape::Polygon(pts) => {
            let pts = inflate(pts, grow);
            if pts.len() >= 3 {
                emit(Prim::Polygon { pts, fill: CLEAR, stroke });
            }
        }
        Shape::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
            let outer = r_outer + grow;
            if outer > 0.0 {
                let inner = r_inner.clamp(0.0, outer);
                emit(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0, a1, fill: CLEAR, stroke });
            }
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

/// Shrinks the polygon by `inset` points along its edges' inward normals, keeping the result
/// inside the original outline. Moving every vertex towards the centroid can push a concave
/// vertex outside: the centroid of a deep notch sits outside the shape, so the inset would paint
/// over the background. Each vertex instead moves to the intersection of its two offset edges; a
/// reflex vertex — whose offset intersection falls outside — stays at its original position, so
/// the contour touches the boundary there instead of leaving it.
fn deflate(pts: &[[f32; 2]], inset: f32) -> Vec<[f32; 2]> {
    if inset <= 0.0 || pts.len() < 3 {
        return pts.to_vec();
    }
    let n = pts.len();
    // Twice the signed area: positive for a screen-clockwise outline (y grows down).
    let twice_area: f32 = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    if twice_area.abs() <= 1e-6 {
        return pts.to_vec();
    }
    // Unit normal pointing into the polygon, for the edge `a -> b`.
    let inward = |a: [f32; 2], b: [f32; 2]| -> [f32; 2] {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 1e-6 {
            return [0.0, 0.0];
        }
        if twice_area > 0.0 { [-dy / len, dx / len] } else { [dy / len, -dx / len] }
    };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (p0, p1, p2) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
        let (n1, n2) = (inward(p0, p1), inward(p1, p2));
        let (d1, d2) = ([p1[0] - p0[0], p1[1] - p0[1]], [p2[0] - p1[0], p2[1] - p1[1]]);
        let len1 = (d1[0].powi(2) + d1[1].powi(2)).sqrt();
        let len2 = (d2[0].powi(2) + d2[1].powi(2)).sqrt();
        if len1 <= 1e-6 || len2 <= 1e-6 {
            out.push(p1);
            continue;
        }
        // The corner's turn, oriented so positive is convex for either winding.
        let turn = ((d1[0] * d2[1] - d1[1] * d2[0]) * twice_area.signum()) / (len1 * len2);
        if turn < -1e-6 {
            // Reflex corner: its offset intersection lies outside the shape, so the vertex stays
            // where it is. This local test keeps the inset O(n) instead of scanning the whole
            // polygon for every vertex.
            out.push(p1);
            continue;
        }
        let moved = if turn <= 1e-6 {
            // Collinear edges: slide the vertex along the shared normal.
            [p1[0] + n1[0] * inset, p1[1] + n1[1] * inset]
        } else {
            let a1 = [p1[0] + n1[0] * inset, p1[1] + n1[1] * inset];
            let a2 = [p2[0] + n2[0] * inset, p2[1] + n2[1] * inset];
            let det = d1[0] * d2[1] - d1[1] * d2[0];
            let (rx, ry) = (a2[0] - a1[0], a2[1] - a1[1]);
            let t = (rx * d2[1] - ry * d2[0]) / det;
            [a1[0] + t * d1[0], a1[1] + t * d1[1]]
        };
        // A convex corner's intersection lies on the inward side of both adjacent edges; when a
        // degenerate corner breaks that, keep the vertex rather than leave the shape.
        let inward_side =
            (moved[0] - p1[0]) * n1[0] + (moved[1] - p1[1]) * n1[1] >= -1e-3 && (moved[0] - p1[0]) * n2[0] + (moved[1] - p1[1]) * n2[1] >= -1e-3;
        out.push(if inward_side { moved } else { p1 });
    }
    out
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

/// Normalized Gaussian weights for [`BLUR_LAYERS`] copies spaced `radius / BLUR_LAYERS` apart.
/// `radius` is the outermost offset and `sigma` the Gaussian standard deviation; the weights
/// decrease from the innermost copy outwards and sum to 1, so the layer alphas sum to the
/// requested opacity. This is a multi-layer approximation, not a raster Gaussian.
fn gaussian_weights(radius: f32, sigma: f32) -> [f32; BLUR_LAYERS] {
    let mut weights = [0.0; BLUR_LAYERS];
    let mut sum = 0.0;
    for (i, weight) in weights.iter_mut().enumerate() {
        let r = radius * (i + 1) as f32 / BLUR_LAYERS as f32;
        *weight = (-(r * r) / (2.0 * sigma * sigma)).exp();
        sum += *weight;
    }
    if sum > 0.0 {
        for weight in &mut weights {
            *weight /= sum;
        }
    }
    weights
}

/// An outer shadow: one offset copy, or a Gaussian-weighted stack of expanding copies when it has
/// a blur radius.
fn outer_shadow(shape: &Shape<'_>, shadow: &ChartShadow, out: &mut Vec<Prim>) {
    let color = shadow.color.unwrap_or(BLACK);
    let opacity = percent(shadow.alpha);
    let ShadowOffset { dx, dy, blur } = shadow_offset(shadow);
    if opacity <= 0.0 || (dx == 0.0 && dy == 0.0 && blur <= 0.0) {
        return;
    }
    if blur <= 0.0 {
        grown(shape, 0.0, color, &mut |prim| {
            if let Some(copy) = tinted(prim, color, opacity) {
                out.push(shifted(copy, dx, dy));
            }
        });
        return;
    }
    // Outermost (largest, faintest) first, so the copies build up towards the shape. `sigma` is
    // `blur / 2`, which puts the requested blur radius at two standard deviations.
    let weights = gaussian_weights(blur, blur / 2.0);
    for i in (1..=BLUR_LAYERS).rev() {
        let grow = blur * i as f32 / BLUR_LAYERS as f32;
        grown(shape, grow, color, &mut |prim| {
            if let Some(copy) = tinted(prim, color, opacity * weights[i - 1]) {
                out.push(shifted(copy, dx, dy));
            }
        });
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

/// A glow: expanding outlines weighted by the same Gaussian kernel, painted from the outermost
/// inwards. A multi-layer approximation of a raster glow.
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
    let width = (radius / BLUR_LAYERS as f32).max(0.5);
    let weights = gaussian_weights(radius, radius / 2.0);
    for ring in (1..=BLUR_LAYERS).rev() {
        let grow = radius * ring as f32 / BLUR_LAYERS as f32;
        if let Some(color) = tint(color, opacity * weights[ring - 1]) {
            outline(shape, grow, color, width, &mut |prim| out.push(prim));
        }
    }
}

/// A soft edge applied over a fill that was not replaced by [`feathered_fill`] (a picture,
/// pattern or gradient fill): inset bands inside the boundary with decreasing alpha.
fn soft_edge(shape: &Shape<'_>, fill: Rgba, soft: &ChartSoftEdge, out: &mut Vec<Prim>) {
    let radius = fitted_radius(shape, length(Some(soft.radius)));
    if radius <= 0.0 {
        return;
    }
    let band = radius / SOFT_EDGE_LAYERS as f32;
    for layer in 0..SOFT_EDGE_LAYERS {
        let (outer, inner) = (band * layer as f32, band * (layer + 1) as f32);
        let (Some(outer_pts), Some(inner_pts)) = (inset_outline(shape, outer), inset_outline(shape, inner)) else {
            continue;
        };
        // The outermost band keeps most of the fill's alpha; the innermost fades to transparent.
        let level = (SOFT_EDGE_LAYERS - layer) as f32 / (SOFT_EDGE_LAYERS + 1) as f32;
        let Some(color) = tint(fill, level) else { continue };
        edge_quads(&outer_pts, &inner_pts, color, out);
    }
}

/// The shape's boundary shrunk by `inset` points, as polygon points. Wedges have no inset ring.
/// A rectangle collapses to its centre lines once the inset reaches half its smaller side; the
/// zero-width outline is kept so the innermost band still spans from the previous inset to it.
fn inset_outline(shape: &Shape<'_>, inset: f32) -> Option<Vec<[f32; 2]>> {
    match *shape {
        Shape::Rect { x, y, w, h } => {
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let (ix, iy) = (inset.min(w / 2.0).max(0.0), inset.min(h / 2.0).max(0.0));
            let (iw, ih) = (w - 2.0 * ix, h - 2.0 * iy);
            (iw >= 0.0 && ih >= 0.0).then(|| vec![[x + ix, y + iy], [x + ix + iw, y + iy], [x + ix + iw, y + iy + ih], [x + ix, y + iy + ih]])
        }
        Shape::Polygon(pts) => (pts.len() >= 3).then(|| deflate(pts, inset)),
        Shape::Wedge { .. } => None,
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

/// A reflection: strips below the shape, fading from `start_alpha` to `end_alpha`.
///
/// Rectangles keep flat horizontal strips. Polygons and wedge outlines are mirrored across their
/// bottom edge and clipped into the same numbered strips with Sutherland–Hodgman, so a mirrored
/// copy is divided into fading bands while each primitive still carries one fill.
fn reflection(shape: &Shape<'_>, fill: Rgba, reflection: &ChartReflection, out: &mut Vec<Prim>) {
    let size_y = reflection.size_y.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 });
    let start = reflection.start_alpha.unwrap_or(100).min(100) as f32 / 100.0;
    let end = reflection.end_alpha.unwrap_or(0).min(100) as f32 / 100.0;
    let distance = length(reflection.distance);
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let height = h * size_y;
            if height <= 0.0 || w <= 0.0 || !height.is_finite() {
                return;
            }
            let slice = height / REFLECTION_SLICES as f32;
            for i in 0..REFLECTION_SLICES {
                let Some(color) = tint(fill, reflection_opacity(start, end, i)) else { continue };
                out.push(Prim::Rect { x, y: y + h + distance + i as f32 * slice, w, h: slice, fill: Some(color), stroke: None, radius: 0.0 });
            }
        }
        Shape::Polygon(_) | Shape::Wedge { .. } => {
            let pts = shape_outline(shape);
            let (top, bottom) = y_extent(&pts);
            let height = (bottom - top) * size_y;
            if pts.len() < 3 || height <= 0.0 || !height.is_finite() {
                return;
            }
            // Fill the reflected band: distance offsets it, size_y scales the mirrored extent.
            let mirrored: Vec<[f32; 2]> = pts.iter().map(|p| [p[0], bottom + distance + (bottom - p[1]) * size_y]).collect();
            let slice = height / REFLECTION_SLICES as f32;
            for i in 0..REFLECTION_SLICES {
                let band_top = bottom + distance + i as f32 * slice;
                let clipped = clip_y_band(&mirrored, band_top, band_top + slice);
                if clipped.len() < 3 {
                    continue;
                }
                let Some(color) = tint(fill, reflection_opacity(start, end, i)) else { continue };
                out.push(Prim::Polygon { pts: clipped, fill: color, stroke: None });
            }
        }
    }
}

/// The fade fraction of reflection strip `index`, at the strip's midpoint.
fn reflection_opacity(start: f32, end: f32, index: usize) -> f32 {
    let t = (index as f32 + 0.5) / REFLECTION_SLICES as f32;
    start + (end - start) * t
}

/// The shape's boundary as polygon points; wedges are sampled along both arcs and radial edges.
fn shape_outline(shape: &Shape<'_>) -> Vec<[f32; 2]> {
    match *shape {
        Shape::Rect { x, y, w, h } => vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        Shape::Polygon(pts) => pts.to_vec(),
        Shape::Wedge { cx, cy, r_outer, r_inner, a0, a1 } => {
            let mut pts = arc_points(cx, cy, r_outer, a0, a1);
            if r_inner > 0.0 {
                pts.extend(arc_points(cx, cy, r_inner, a1, a0));
            } else {
                pts.push([cx, cy]);
            }
            pts
        }
    }
}

/// Points along a circle's arc from `a0` to `a1`; angles are radians clockwise from 12 o'clock.
fn arc_points(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<[f32; 2]> {
    let sweep = a1 - a0;
    let steps = ((r.abs() * sweep.abs() / 2.0).ceil() as usize).clamp(4, 256);
    (0..=steps)
        .map(|k| {
            let a = a0 + sweep * k as f32 / steps as f32;
            [cx + r * a.sin(), cy - r * a.cos()]
        })
        .collect()
}

/// The lowest and highest y of a point set; `(0, 0)` for an empty one.
fn y_extent(pts: &[[f32; 2]]) -> (f32, f32) {
    pts.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(top, bottom), p| (top.min(p[1]), bottom.max(p[1])))
}

/// Sutherland–Hodgman clipping of a polygon to the horizontal band `y_min..=y_max`.
fn clip_y_band(pts: &[[f32; 2]], y_min: f32, y_max: f32) -> Vec<[f32; 2]> {
    let above = clip_half_plane(pts, y_min, true);
    clip_half_plane(&above, y_max, false)
}

/// Clips a polygon to one horizontal half-plane (`p.y >= bound` or `p.y <= bound`).
fn clip_half_plane(pts: &[[f32; 2]], bound: f32, keep_above: bool) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    let Some(&last) = pts.last() else { return out };
    let inside = |p: [f32; 2]| if keep_above { p[1] >= bound } else { p[1] <= bound };
    let mut prev = last;
    let mut prev_in = inside(prev);
    for &cur in pts {
        let cur_in = inside(cur);
        if cur_in {
            if !prev_in {
                out.push(intersect_y(prev, cur, bound));
            }
            out.push(cur);
        } else if prev_in {
            out.push(intersect_y(prev, cur, bound));
        }
        prev = cur;
        prev_in = cur_in;
    }
    out
}

/// The point on the segment `a..b` at height `y`.
fn intersect_y(a: [f32; 2], b: [f32; 2], y: f32) -> [f32; 2] {
    let dy = b[1] - a[1];
    let t = if dy.abs() < 1e-6 { 0.0 } else { (y - a[1]) / dy };
    [a[0] + (b[0] - a[0]) * t, y]
}

// ------------------------------------------------------------------ text effects

/// Opacity of one glow copy relative to the requested glow opacity: eight overlapping copies build
/// up a faint halo instead of opaque text.
const TEXT_GLOW_ALPHA: f32 = 0.25;

/// The text copies to paint behind `base` (an otherwise fully built `Prim::Text`).
///
/// Each copy repeats the glyph run at an offset with the effect colour/alpha and no effects of its
/// own, so drawing the returned primitives before `base` puts them behind the real text. Empty (and
/// allocation-free) when no outer shadow or glow is set, keeping effect-free output byte-identical.
pub(super) fn text_effects(base: &Prim) -> Vec<Prim> {
    let Prim::Text { format, color, .. } = base else { return Vec::new() };
    let effects = &format.effects;
    if effects.outer_shadow.is_none() && effects.glow.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(shadow) = &effects.outer_shadow {
        text_shadow(base, shadow, &mut out);
    }
    if let Some(glow) = &effects.glow {
        text_glow(base, *color, glow, &mut out);
    }
    out
}

/// The same text at `(dx, dy)`, in `color`, with its effects cleared so copies never recurse.
fn text_copy(base: &Prim, dx: f32, dy: f32, color: Rgba) -> Prim {
    let Prim::Text { x, y, text, size, bold, align, valign, rotation, role, format, color: _ } = base else {
        return base.clone();
    };
    let mut format = format.clone();
    format.effects = ChartEffects::default();
    Prim::Text {
        x: x + dx,
        y: y + dy,
        text: text.clone(),
        size: *size,
        color,
        bold: *bold,
        align: *align,
        valign: *valign,
        rotation: *rotation,
        role: role.clone(),
        format,
    }
}

/// An outer text shadow: one offset copy, or a Gaussian-weighted fan pushed further along
/// `direction` when it has a blur radius. The fan's alphas sum to the requested opacity.
fn text_shadow(base: &Prim, shadow: &ChartShadow, out: &mut Vec<Prim>) {
    let color = shadow.color.unwrap_or(BLACK);
    let opacity = percent(shadow.alpha);
    let distance = length(shadow.distance);
    let blur = length(shadow.blur);
    if opacity <= 0.0 || (distance == 0.0 && blur == 0.0) {
        return;
    }
    let angle = shadow.direction.filter(|v| v.is_finite()).unwrap_or(0.0).to_radians();
    let (ux, uy) = (angle.cos(), angle.sin());
    if blur <= 0.0 {
        if let Some(color) = tint(color, opacity) {
            out.push(text_copy(base, distance * ux, distance * uy, color));
        }
        return;
    }
    // Outermost (faintest) first, so the copies build up towards the text. `sigma = blur / 2`
    // puts the requested radius at two standard deviations; this is a layer stack, not a raster
    // blur.
    let weights = gaussian_weights(blur, blur / 2.0);
    for layer in (1..=BLUR_LAYERS).rev() {
        let offset = distance + blur * layer as f32 / BLUR_LAYERS as f32;
        if let Some(color) = tint(color, opacity * weights[layer - 1]) {
            out.push(text_copy(base, offset * ux, offset * uy, color));
        }
    }
}

/// A text glow: [`BLUR_LAYERS`] copies spread evenly around a circle at `radius`, each at a low
/// alpha. A zero radius emits nothing.
fn text_glow(base: &Prim, color: Rgba, glow: &ChartGlow, out: &mut Vec<Prim>) {
    let radius = length(glow.radius);
    if radius <= 0.0 {
        return;
    }
    let opacity = percent(glow.alpha) * TEXT_GLOW_ALPHA;
    let Some(color) = tint(glow.color.unwrap_or(color), opacity) else { return };
    for layer in 0..BLUR_LAYERS {
        let angle = std::f32::consts::TAU * layer as f32 / BLUR_LAYERS as f32;
        out.push(text_copy(base, radius * angle.cos(), radius * angle.sin(), color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_model::ChartEffects;

    fn rect() -> Shape<'static> {
        Shape::Rect { x: 10.0, y: 20.0, w: 40.0, h: 30.0 }
    }

    const FILL: Rgba = [0x15, 0x60, 0x82, 0xFF];

    /// Both groups in draw order: backdrop first, overlay after the fill.
    fn prims(effects: &ChartEffects) -> Vec<Prim> {
        let mut out = backdrop(&rect(), FILL, effects);
        out.extend(overlay(&rect(), FILL, effects));
        out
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
    fn text_shadow_emits_an_offset_copy() {
        let effects = ChartEffects { outer_shadow: Some(ChartShadow { distance: Some(5.0), ..Default::default() }), ..Default::default() };
        let base = Prim::Text {
            role: "title".into(),
            format: Box::new(gridcraft_model::ChartTextFormat { effects, ..Default::default() }),
            x: 10.0,
            y: 20.0,
            text: "Hi".into(),
            size: 12.0,
            color: [0, 0, 0, 255],
            bold: false,
            align: crate::HAlign::Center,
            valign: crate::VAlign::Top,
            rotation: 0.0,
        };
        let out = text_effects(&base);
        assert_eq!(out.len(), 1, "{out:?}");
        let Prim::Text { x, y, color, .. } = &out[0] else { panic!("text copy: {out:?}") };
        assert!((x - 15.0).abs() < 0.01 && (y - 20.0).abs() < 0.01);
        assert!(color[3] > 0);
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
        assert_eq!(out.len(), BLUR_LAYERS);
        let widths: Vec<f32> = out.iter().filter_map(|p| rect_prim(p).map(|(_, _, w, _, _)| w)).collect();
        assert_eq!(widths.len(), BLUR_LAYERS);
        assert!(widths.windows(2).all(|w| w[0] > w[1]), "outermost first: {widths:?}");
        let alphas: Vec<u8> = out.iter().filter_map(|p| rect_prim(p).map(|(_, _, _, _, c)| c[3])).collect();
        assert!(alphas.windows(2).all(|w| w[0] < w[1]), "the outermost copy is the faintest: {alphas:?}");
        // Direction 90° points down: the outermost copy starts one grow above the shifted top.
        let (_, y, w, _, _) = rect_prim(&out[0]).expect("a rect copy");
        let grow = (w - 40.0) / 2.0;
        assert!((y - (20.0 - grow + 2.0)).abs() < 0.01, "offset downwards: {y} (grow {grow})");
    }

    #[test]
    fn blur_layers_are_gaussian_and_sum_to_the_opacity() {
        let effects = ChartEffects {
            outer_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                alpha: Some(100),
                distance: Some(1.0),
                blur: Some(8.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = prims(&effects);
        let alphas: Vec<u32> = out.iter().filter_map(|p| rect_prim(p).map(|(_, _, _, _, c)| c[3] as u32)).collect();
        assert_eq!(alphas.len(), BLUR_LAYERS);
        // Painted outermost first: alpha decreases towards the outside.
        assert!(alphas.windows(2).all(|w| w[0] < w[1]), "Gaussian falloff outward: {alphas:?}");
        let sum: u32 = alphas.iter().sum();
        assert!((sum as i32 - 255).abs() <= 12, "weights sum to the requested opacity: {sum}");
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
    fn soft_edge_emits_an_inset_interior_and_fading_bands() {
        let effects = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        assert!(overlay_feathered(&rect(), &effects).is_empty(), "a feathered fill gets no second soft-edge overlay");
        assert!(!overlay(&rect(), FILL, &effects).is_empty(), "a non-feathered fill still needs the overlay bands");
        let out = feathered_fill(&rect(), FILL, &effects).expect("a feathered solid fill");
        let Prim::Rect { x, y, w, h, fill, .. } = out[0] else { panic!("interior first: {:?}", out[0]) };
        assert_eq!((x, y, w, h), (14.0, 24.0, 32.0, 22.0), "interior inset by the radius");
        assert_eq!(fill, Some(FILL));
        assert_eq!(out.len(), 1 + SOFT_EDGE_LAYERS * 4, "interior plus one quad per edge per band: {out:?}");
        let mut alphas = Vec::new();
        for layer in 0..SOFT_EDGE_LAYERS {
            let band = &out[1 + layer * 4..1 + (layer + 1) * 4];
            for p in band {
                let Prim::Polygon { pts, fill, .. } = p else { panic!("soft-edge band quad: {p:?}") };
                assert_eq!(pts.len(), 4);
                assert!(pts.iter().all(|q| (10.0..=50.0).contains(&q[0]) && (20.0..=50.0).contains(&q[1])), "inside: {p:?}");
                assert!(fill[3] > 0 && fill[3] < 255, "alpha band: {fill:?}");
            }
            let Prim::Polygon { fill, .. } = &band[0] else { panic!("soft-edge band quad: {:?}", band[0]) };
            alphas.push(fill[3]);
        }
        assert!(alphas[0] < alphas[1] && alphas[1] < alphas[2], "the fill fades towards the edge: {alphas:?}");
    }

    #[test]
    fn a_narrow_soft_edge_fits_its_bands_within_the_shape() {
        let effects = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 5.0 }), ..Default::default() };
        let thin = Shape::Rect { x: 0.0, y: 0.0, w: 2.0, h: 20.0 };
        let out = feathered_fill(&thin, FILL, &effects).expect("a thin bar still gets feathered bands");
        assert!(!out.is_empty(), "the narrow bar keeps visible geometry");
        for p in &out {
            match p {
                Prim::Rect { x, y, w, h, .. } => {
                    assert!(*x >= -0.01 && *x + *w <= 2.01 && *y >= -0.01 && *y + *h <= 20.01, "inside the bar: {p:?}");
                }
                Prim::Polygon { pts, .. } => {
                    assert!(pts.iter().all(|q| (-0.01..=2.01).contains(&q[0]) && (-0.01..=20.01).contains(&q[1])), "inside the bar: {p:?}");
                }
                other => panic!("unexpected soft-edge primitive: {other:?}"),
            }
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
    fn reflection_mirrors_rectangles_polygons_and_wedges() {
        let effects = ChartEffects {
            reflection: Some(ChartReflection { distance: Some(2.0), size_y: Some(50.0), ..Default::default() }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), REFLECTION_SLICES, "rectangles keep their flat strips");
        let (_, y, _, h, _) = rect_prim(&out[0]).expect("a rect strip");
        assert!((y - 52.0).abs() < 0.01 && (h - 30.0 * 0.5 / REFLECTION_SLICES as f32).abs() < 0.01, "{y},{h}");

        let poly_pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let poly = backdrop(&Shape::Polygon(&poly_pts), [0, 0, 0, 255], &effects);
        assert!(!poly.is_empty(), "polygon reflection emits mirrored strips");
        for p in &poly {
            let Prim::Polygon { pts, .. } = p else { panic!("a mirrored polygon strip: {p:?}") };
            assert!(pts.len() >= 3);
            assert!(pts.iter().all(|q| q[1] >= 10.0 - 0.01), "below the bottom edge: {pts:?}");
        }

        let wedge = Shape::Wedge { cx: 20.0, cy: 20.0, r_outer: 10.0, r_inner: 0.0, a0: 0.0, a1: std::f32::consts::PI };
        let wedge_out = backdrop(&wedge, [0, 0, 0, 255], &effects);
        assert!(!wedge_out.is_empty(), "wedge reflection emits mirrored strips");
        for p in &wedge_out {
            let Prim::Polygon { pts, .. } = p else { panic!("a mirrored wedge strip: {p:?}") };
            assert!(pts.len() >= 3);
            assert!(pts.iter().all(|q| q[1] >= 30.0 - 0.01), "below the wedge's bottom: {pts:?}");
        }
    }

    #[test]
    fn blur_is_skipped() {
        let effects = ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 5.0 }), ..Default::default() };
        assert!(prims(&effects).is_empty());
    }

    /// A polygon mirror only draws when the mapped points reach the fading bands: `distance`
    /// offsets the copy and `size_y` scales it, exactly as the rectangle path already does.
    #[test]
    fn polygon_reflection_applies_distance_and_size() {
        let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let shape = Shape::Polygon(&pts);
        let edges = |distance: f32, size_y: f32| {
            let effects = ChartEffects {
                reflection: Some(ChartReflection { distance: Some(distance), size_y: Some(size_y), ..Default::default() }),
                ..Default::default()
            };
            let out = backdrop(&shape, [0, 0, 0, 255], &effects);
            let ys: Vec<f32> = out
                .iter()
                .flat_map(|p| match p {
                    Prim::Polygon { pts, .. } => pts.iter().map(|q| q[1]).collect::<Vec<_>>(),
                    _ => Vec::new(),
                })
                .collect();
            (out.len(), ys.iter().copied().fold(f32::NEG_INFINITY, f32::max))
        };
        let (near, near_bottom) = edges(1.0, 100.0);
        assert!(near > 0, "a close reflection draws");
        assert!((near_bottom - 21.0).abs() < 0.5, "full size mirrors the whole height: {near_bottom}");
        let (far, far_bottom) = edges(30.0, 50.0);
        assert!(far > 0, "a distant, halved reflection still draws: {far} strips");
        assert!((far_bottom - 45.0).abs() < 0.5, "half the height below a 30pt gap: {far_bottom}");
    }

    /// Whether `p` is inside or on the boundary of the simple polygon `pts` (even-odd rule).
    fn point_in_polygon(p: [f32; 2], pts: &[[f32; 2]]) -> bool {
        let n = pts.len();
        let mut inside = false;
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            if len2 > 0.0 {
                let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
                let (cx, cy) = (a[0] + t * dx, a[1] + t * dy);
                if (p[0] - cx).powi(2) + (p[1] - cy).powi(2) <= 1e-6 {
                    return true;
                }
            }
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                if p[0] < x {
                    inside = !inside;
                }
            }
        }
        inside
    }

    #[test]
    fn a_concave_polygon_inset_stays_inside_the_area() {
        // A top edge with a deep notch (the centroid sits outside the shape): moving the notch
        // vertex towards it would paint the soft-edge interior above the boundary.
        let pts = [[0.0, 0.0], [50.0, 90.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let shape = Shape::Polygon(&pts);
        let effects = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 5.0 }), ..Default::default() };
        let out = feathered_fill(&shape, FILL, &effects).expect("a feathered polygon fill");
        let Prim::Polygon { pts: interior, fill, .. } = &out[0] else { panic!("interior first: {:?}", out[0]) };
        assert_eq!(*fill, FILL);
        assert_eq!(interior.len(), pts.len());
        assert!(interior.iter().all(|&q| point_in_polygon(q, &pts)), "the inset interior must stay inside the area: {interior:?}");
        for p in &out {
            let Prim::Polygon { pts, .. } = p else { continue };
            assert!(
                pts.iter().all(|&q| (0.0..=100.0).contains(&q[0])
                    && (0.0..=100.0).contains(&q[1])
                    && point_in_polygon(q, &[[0.0, 0.0], [50.0, 90.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]])),
                "band geometry leaves the area: {pts:?}"
            );
        }
        // The interior really is inset from the boundary where the offset edges meet.
        assert!(interior[0][0] > 1.0 && interior[0][1] > 1.0, "the corner moved inward: {interior:?}");
    }
}
