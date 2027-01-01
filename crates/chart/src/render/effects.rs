//! DrawingML effects as a mix of raster layers and primitives.
//!
//! Every blurred effect is rasterised into one PNG image primitive ([`rasterfx`]): the shape's
//! anti-aliased coverage is scan-converted, blurred by a separable Gaussian (radius → σ = radius
//! / 2), tinted and drawn. Screen, PDF and SVG all paint images, so the blur is identical in all
//! three instead of the old multi-copy fan. When the padded mask would exceed the raster budget,
//! or a drawing's convolution work allowance is exhausted, the old vector approximation (or the
//! crisp fill for `a:blur`) remains as the bounded fallback. Effects are split by draw order:
//!
//! - [`backdrop`] paints behind the shape: outer shadow, reflection, glow.
//! - [`filtered_fill`] replaces the shape's own solid fill when `a:blur` or `a:softEdge` changes
//!   its alpha; painting an opaque fill underneath would hide those filters.
//! - [`overlay`] paints over the fill: an inner shadow.
//!
//! Details:
//! - **Outer shadow** — a shifted coverage mask, blurred when `blur` is set (a single sharp copy
//!   otherwise). `align` overrides `direction` (l/ t/ r/ b/ tl/ tr/ bl/ br map to the eight
//!   compass angles); `rotateWithShape` (default true) rotates the offset by the element's own
//!   transform. Chart shapes have no transform, so only text rotation reaches it.
//! - **Inner shadow** — the shape's coverage minus a shifted, blurred copy, emitted after the
//!   fill. Without a blur radius the older edge-quad ring remains (exact for rectangles).
//! - **Glow** — the coverage mask blurred by `radius`.
//! - **Soft edge** — the coverage multiplied by its own blur, replacing the fill.
//! - **Reflection** — mirrored strips below the shape (polygons and wedges included). With a
//!   `blur` radius the mirror is rasterised and blurred; a sharp reflection keeps the strips.
//!   `size_y`, `distance`, and the alpha endpoints are honoured; `direction` and `size_x` are not.
//! - **Blur** — the shape's solid fill replaced by its blurred raster. Picture, pattern and
//!   gradient fills keep the crisp fill (the filter is skipped; see `docs/chart-parity.md`).
//!
//! Text: the chart renderer pre-expands the outer shadow and glow into copies of the same
//! [`Prim::Text`](crate::Prim) (a Gaussian fan for a shadow blur). Inner shadow, soft edge,
//! reflection and blur need the glyph coverage itself: the screen painter builds a glyph mask
//! from the shaped text and SVG emits native filters; PDF keeps the copy fan and documents the
//! missing filters. A text shadow also honours `align` and rotates its offset with the text when
//! `rotateWithShape` is on.
//!
//! Wedge inner shadows keep the edge-ring fallback; a wedge has no inset outline. Series effects
//! cover columns/bars, area strips, and pie/doughnut wedges. Line series, point markers,
//! funnel/treemap shapes and legend swatches have no effects draw site.
//!
//! A primitive's colour is straight (non-premultiplied) RGBA, so alpha is simply scaled.
//! All lengths are chart points and angles are degrees clockwise from 3 o'clock, as in the model.

use gridcraft_model::{ChartEffects, ChartGlow, ChartReflection, ChartShadow, ChartSoftEdge};

use super::rasterfx;
use super::{Prim, Rgba};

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
/// reflection. `hollow` is set when the shape is painted without a body fill (an unfilled
/// legend): its glow is kept outside the shape's interior so it cannot paint a panel the shape
/// never asked for.
pub(super) fn backdrop(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects, budget: &mut rasterfx::Budget, hollow: bool) -> Vec<Prim> {
    if effects.outer_shadow.is_none() && effects.reflection.is_none() && effects.glow.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(spec) = &effects.outer_shadow {
        outer_shadow(shape, spec, budget, &mut out);
    }
    if let Some(spec) = &effects.reflection {
        reflection(shape, fill, spec, budget, &mut out);
    }
    if let Some(spec) = &effects.glow {
        glow(shape, fill, spec, budget, &mut out, hollow);
    }
    // `effects.blur` is intentionally skipped: see the module documentation.
    out
}

/// What [`filtered_fill`] did with a shape's own fill, so [`overlay`] knows whether the soft-edge
/// vector fallback still needs to paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FillFilter {
    /// No filtered fill applies: the caller kept its own fill (picture, pattern, gradient).
    Skipped,
    /// The raster filter replaced the fill; `soft_edge` records whether that filter was the soft
    /// edge itself rather than a blur that returned early.
    Rasterised { soft_edge: bool },
    /// A filter is set but could not be rasterised (area limit or exhausted work allowance).
    Unavailable,
}

/// The primitives to paint *over* `shape`'s fill. An inner shadow is an alpha overlay; emitting
/// it after the fill is what makes it visible over an opaque one. Empty (and allocation-free)
/// when no overlay effect is set.
pub(super) fn overlay(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects, budget: &mut rasterfx::Budget, fill_filter: FillFilter) -> Vec<Prim> {
    if effects.inner_shadow.is_none() && effects.soft_edge.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    // The vector band fallback runs only when the raster soft edge did not replace the fill: a
    // non-solid fill keeps its crisp fill, a blur-only filter still gets the bands, and a filter
    // denied by the work allowance uses the cheap bands without retrying convolution. Inner
    // shadows stay independent of the fill choice.
    let soft_edge_bands = match fill_filter {
        FillFilter::Skipped => false,
        FillFilter::Rasterised { soft_edge } => !soft_edge,
        FillFilter::Unavailable => true,
    };
    if let Some(spec) = &effects.soft_edge
        && spec.radius > 0.0
        && soft_edge_bands
    {
        soft_edge(shape, fill, spec, &mut out);
    }
    if let Some(spec) = &effects.inner_shadow {
        inner_shadow(shape, spec, budget, &mut out);
    }
    out
}

/// The shape's own fill when `a:blur` or `a:softEdge` replaces it with a filtered raster, or
/// `None` for the caller's normal fill.
///
/// Both filters change the shape's alpha, so painting an opaque fill underneath would hide them.
/// A caller with a picture, pattern or gradient fill keeps that fill (the filters are skipped,
/// documented in `docs/chart-parity.md`). Empty when neither effect is set, so effect-free output
/// is byte-identical.
pub(super) fn filtered_fill(
    shape: &Shape<'_>,
    fill: Rgba,
    effects: &ChartEffects,
    budget: &mut rasterfx::Budget,
    soft_edge_applied: &mut bool,
) -> Option<Prim> {
    *soft_edge_applied = false;
    // An unfilled (fully transparent) shape has no body to filter: rasterising it would emit a
    // transparent image that still consumes the export image budget.
    if fill[3] == 0 {
        return None;
    }
    // A blur and a soft edge compose into one filtered mask; returning after the blur would let
    // the vector soft-edge bands paint sharp edges back over it.
    if let (Some(blur), Some(soft)) = (&effects.blur, &effects.soft_edge)
        && blur.radius > 0.0
        && soft.radius > 0.0
    {
        let points = shape_outline(shape);
        let pad = blur.radius * 2.0 + soft.radius * 2.0 + 1.0;
        if rasterfx::try_spend_pair(&points, pad, blur.radius, soft.radius, budget)
            && let Some(mut prim) = rasterfx::coverage(&points, pad)
                .map(|mask| mask.blurred(blur.radius).multiply(&mask.blurred(soft.radius)))
                .and_then(|mask| mask.image(fill, 1.0, Some(fill)))
        {
            // The blur spreads past the original boundary: leave the image unclipped so its padded
            // Gaussian falloff survives, and keep the original outline only for the crisp PDF
            // fallback.
            if let Prim::Image { fallback_clip, .. } = &mut prim {
                *fallback_clip = Some(points.clone());
            }
            *soft_edge_applied = true;
            return Some(prim);
        }
        return None;
    }
    if let Some(blur) = &effects.blur
        && blur.radius > 0.0
        && let Some(mut prim) = rasterfx::blurred_shape(shape, fill, blur.radius, budget)
    {
        if let Prim::Image { fallback_clip, .. } = &mut prim {
            *fallback_clip = Some(shape_outline(shape));
        }
        return Some(prim);
    }
    if let Some(soft) = &effects.soft_edge
        && soft.radius > 0.0
    {
        let points = shape_outline(shape);
        let pad = soft.radius * 2.0 + 1.0;
        if rasterfx::try_spend(&points, pad, soft.radius, budget)
            && let Some(mut prim) = rasterfx::coverage(&points, pad)
                .map(|mask| mask.multiply(&mask.blurred(soft.radius)))
                .and_then(|mask| mask.image(fill, 1.0, Some(fill)))
        {
            // Carry the original outline: the PDF fallback fills exactly this shape when the
            // image budget refuses the raster, instead of the padded image rectangle.
            if let Prim::Image { clip, fallback_clip, .. } = &mut prim {
                *clip = Some(std::sync::Arc::new(points.clone()));
                *fallback_clip = Some(points.clone());
            }
            *soft_edge_applied = true;
            return Some(prim);
        }
    }
    None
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

/// Twice the signed area of `pts` (positive is counter-clockwise in the polygon's coordinate space).
fn outline_signed_area(pts: &[[f32; 2]]) -> f32 {
    let Some(&origin) = pts.first() else { return 0.0 };
    let (ox, oy) = (origin[0], origin[1]);
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        sum += (a[0] - ox) * (b[1] - oy) - (b[0] - ox) * (a[1] - oy);
    }
    sum * 0.5
}

/// Even-odd membership of `p` in the closed polygon `pts`.
fn inside_outline(p: [f32; 2], pts: &[[f32; 2]]) -> bool {
    let mut inside = false;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// Most edge-vs-outline containment tests one inset may perform; past it the caller keeps
/// the crisp fill rather than guessing that a complex outline is contained.
const INSET_CONTAINMENT_WORK: u64 = 1 << 20;

fn segment_side(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn point_on_segment(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> bool {
    let eps = 1e-5;
    p[0] >= a[0].min(b[0]) - eps && p[0] <= a[0].max(b[0]) + eps && p[1] >= a[1].min(b[1]) - eps && p[1] <= a[1].max(b[1]) + eps
}

fn segments_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let (o1, o2, o3, o4) = (segment_side(a, b, c), segment_side(a, b, d), segment_side(c, d, a), segment_side(c, d, b));
    let eps = 1e-5;
    let straddle = |x: f32, y: f32| (x > eps && y < -eps) || (x < -eps && y > eps);
    if straddle(o1, o2) && straddle(o3, o4) {
        return true;
    }
    (o1.abs() <= eps && point_on_segment(a, b, c))
        || (o2.abs() <= eps && point_on_segment(a, b, d))
        || (o3.abs() <= eps && point_on_segment(c, d, a))
        || (o4.abs() <= eps && point_on_segment(c, d, b))
}

/// Whether a whole offset edge stays inside the original outline. Endpoints are already known
/// to be inside, so any contact with an original edge means part of the edge leaves the shape.
fn edge_contained(a: [f32; 2], b: [f32; 2], pts: &[[f32; 2]], work: &mut u64) -> bool {
    for i in 0..pts.len() {
        if *work == 0 {
            return false;
        }
        *work -= 1;
        if segments_cross(a, b, pts[i], pts[(i + 1) % pts.len()]) {
            return false;
        }
    }
    true
}

/// Offsets a simple polygon inward by `inset` points along its inward edge miters.
///
/// Returns `None` when an offset vertex or edge would leave the original fill — a concave notch
/// narrower than the inset, a retraced zero-width contour, or a collapsed polygon — so callers
/// keep the crisp geometry instead of painting outside it.
fn inset_polygon(pts: &[[f32; 2]], inset: f32) -> Option<Vec<[f32; 2]>> {
    let n = pts.len();
    if n < 3 {
        return None;
    }
    if inset <= 0.0 {
        return Some(pts.to_vec());
    }
    let area = outline_signed_area(pts);
    if !area.is_finite() || area == 0.0 {
        return None;
    }
    let sign = area.signum();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let cur = pts[i];
        let next = pts[(i + 1) % n];
        let e0 = [cur[0] - prev[0], cur[1] - prev[1]];
        let e1 = [next[0] - cur[0], next[1] - cur[1]];
        let l0 = e0[0].hypot(e0[1]);
        let l1 = e1[0].hypot(e1[1]);
        if !l0.is_finite() || !l1.is_finite() || l0 <= 0.0 || l1 <= 0.0 {
            return None;
        }
        // For a positive (counter-clockwise) outline the interior lies to the left of each edge.
        let n0 = [-e0[1] / l0 * sign, e0[0] / l0 * sign];
        let n1 = [-e1[1] / l1 * sign, e1[0] / l1 * sign];
        let mut bis = [n0[0] + n1[0], n0[1] + n1[1]];
        let blen = bis[0].hypot(bis[1]);
        if !blen.is_finite() || blen <= 1e-6 {
            return None;
        }
        bis = [bis[0] / blen, bis[1] / blen];
        let cos = bis[0] * n0[0] + bis[1] * n0[1];
        if !cos.is_finite() || cos <= 1e-3 {
            return None;
        }
        let q = [cur[0] + bis[0] * inset / cos, cur[1] + bis[1] * inset / cos];
        if !q[0].is_finite() || !q[1].is_finite() || !inside_outline(q, pts) {
            return None;
        }
        out.push(q);
    }
    let inner_area = outline_signed_area(&out);
    if !inner_area.is_finite() || inner_area * sign <= 0.0 {
        return None;
    }
    let mut work = INSET_CONTAINMENT_WORK;
    for i in 0..n {
        let a = out[i];
        let b = out[(i + 1) % n];
        if !inside_outline([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], pts) || !edge_contained(a, b, pts, &mut work) {
            return None;
        }
        // A collapsed inset (inset past half the polygon's width/height) inverts its edges while
        // its signed area can stay positive: every offset edge must still run along its original.
        let orig = [pts[(i + 1) % n][0] - pts[i][0], pts[(i + 1) % n][1] - pts[i][1]];
        let off = [b[0] - a[0], b[1] - a[1]];
        if off[0] * orig[0] + off[1] * orig[1] <= 0.0 {
            return None;
        }
    }
    Some(out)
}

/// The offset and blur of an outer shadow, in chart points.
struct ShadowOffset {
    dx: f32,
    dy: f32,
    blur: f32,
}

/// The direction an `align` keyword replaces `direction` with: degrees clockwise from 3 o'clock.
/// `ctr` (and an unknown value) keeps the modelled direction. DrawingML says alignment takes
/// precedence over `dir` when present.
fn align_direction(align: &str) -> Option<f32> {
    Some(match align.to_ascii_lowercase().as_str() {
        "l" => 180.0,
        "t" => 270.0,
        "r" => 0.0,
        "b" => 90.0,
        "tl" => 225.0,
        "tr" => 315.0,
        "bl" => 135.0,
        "br" => 45.0,
        _ => return None,
    })
}

/// DrawingML's `direction` is degrees clockwise from 3 o'clock; y grows down, so this is the
/// usual screen-space rotation. `align` overrides the direction, and `rotation` (radians, the
/// element's own transform) rotates the offset when `rotateWithShape` is on (DrawingML's default).
fn shadow_offset(shadow: &ChartShadow, rotation: f32) -> ShadowOffset {
    let distance = length(shadow.distance);
    let degrees =
        shadow.align.as_deref().and_then(align_direction).or_else(|| shadow.direction.filter(|v| v.is_finite())).unwrap_or(0.0).to_radians();
    let rotation = if shadow.rotate_with_shape.unwrap_or(true) { rotation } else { 0.0 };
    let angle = degrees + rotation;
    ShadowOffset { dx: distance * angle.cos(), dy: distance * angle.sin(), blur: length(shadow.blur) }
}

/// Normalized Gaussian weights for [`BLUR_LAYERS`] copies spaced `radius / BLUR_LAYERS` apart.
/// `radius` is the outermost offset and `sigma` the Gaussian standard deviation; the weights
/// decrease from the innermost copy outwards and sum to 1, so the layer alphas sum to the
/// requested opacity. Samples come from the shared [`rasterfx::gaussian_kernel`], so this multi-
/// layer approximation and the raster Gaussian use one definition.
fn layer_weights(radius: f32, sigma: f32) -> [f32; BLUR_LAYERS] {
    // The raster kernel clamps its reach to 512 points, which would give the outer samples
    // past that reach the kernel's tail value and flatten the outermost layers. The Gaussian is
    // scale invariant, so scale radius and sigma down together: their ratio, and therefore the
    // weight ratios, are unchanged while the samples stay inside the kernel's reach.
    let scale = if sigma * 3.0 > 512.0 { 512.0 / (sigma * 3.0) } else { 1.0 };
    let kernel = rasterfx::gaussian_kernel(sigma * scale);
    let radius = radius * scale;
    let centre = (kernel.len() / 2) as f32;
    let mut weights = [0.0; BLUR_LAYERS];
    let mut sum = 0.0;
    for (i, weight) in weights.iter_mut().enumerate() {
        let r = radius * (i + 1) as f32 / BLUR_LAYERS as f32;
        *weight = kernel_sample(&kernel, centre + r);
        sum += *weight;
    }
    if sum > 0.0 {
        for weight in &mut weights {
            *weight /= sum;
        }
    }
    weights
}

/// The kernel's value at a fractional sample position, interpolating between its neighbours.
fn kernel_sample(kernel: &[f32], pos: f32) -> f32 {
    let last = kernel.len() as isize - 1;
    let lo = pos.floor();
    let frac = pos - lo;
    let a = kernel[(lo as isize).clamp(0, last) as usize];
    let b = kernel[(lo as isize + 1).clamp(0, last) as usize];
    a + (b - a) * frac
}

/// An outer shadow: one offset copy, or a Gaussian-weighted stack of expanding copies when it has
/// a blur radius.
fn outer_shadow(shape: &Shape<'_>, shadow: &ChartShadow, budget: &mut rasterfx::Budget, out: &mut Vec<Prim>) {
    let color = shadow.color.unwrap_or(BLACK);
    let opacity = percent(shadow.alpha);
    let ShadowOffset { dx, dy, blur } = shadow_offset(shadow, 0.0);
    if opacity <= 0.0 || (dx == 0.0 && dy == 0.0 && blur <= 0.0) {
        return;
    }
    if blur <= 0.0 {
        if let Some(copy) = with_bounded_shape(shape, |shape| grown(shape, 0.0, color)).flatten().and_then(|p| tinted(p, color, opacity)) {
            out.push(shifted(copy, dx, dy));
        }
        return;
    }
    // A real raster Gaussian when the padded mask fits the budget and the drawing's work
    // allowance affords it; the primitive fan below is the bounded fallback otherwise. The origin
    // moves; the samples stay put so the shadow is displaced exactly once.
    let pad = blur * 2.0 + dx.abs() + dy.abs() + 1.0;
    let points = shape_outline(shape);
    if rasterfx::try_spend(&points, pad, blur, budget)
        && let Some(prim) =
            rasterfx::coverage(&points, pad).map(|mask| mask.moved(dx, dy).blurred(blur)).and_then(|mask| mask.image(color, opacity, None))
    {
        out.push(prim);
        return;
    }
    // Outermost (largest, faintest) first, so the copies build up towards the shape. `sigma` is
    // `blur / 2`, which puts the requested blur radius at two standard deviations.
    let _ = with_bounded_shape(shape, |shape| {
        let weights = layer_weights(blur, blur / 2.0);
        for i in (1..=BLUR_LAYERS).rev() {
            let grow = blur * i as f32 / BLUR_LAYERS as f32;
            if let Some(copy) = grown(shape, grow, color).and_then(|p| tinted(p, color, opacity * weights[i - 1])) {
                out.push(shifted(copy, dx, dy));
            }
        }
    });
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
fn glow(shape: &Shape<'_>, fill: Rgba, glow: &ChartGlow, budget: &mut rasterfx::Budget, out: &mut Vec<Prim>, hollow: bool) {
    let radius = length(glow.radius);
    if radius <= 0.0 {
        return;
    }
    let color = glow.color.unwrap_or(fill);
    let opacity = percent(glow.alpha);
    if opacity <= 0.0 {
        return;
    }
    let points = shape_outline(shape);
    let pad = radius * 2.0 + 1.0;
    if rasterfx::try_spend(&points, pad, radius, budget)
        && let Some(cov) = rasterfx::coverage(&points, pad)
    {
        let mut mask = cov.blurred(radius);
        if hollow {
            // An unfilled shape has no body to glow through: keep only the part of the blurred
            // coverage outside the shape, so the interior stays transparent.
            for (a, c) in mask.alpha.iter_mut().zip(&cov.alpha) {
                *a = (*a * (1.0 - c)).clamp(0.0, 1.0);
            }
        }
        if let Some(prim) = mask.image(color, opacity, None) {
            out.push(prim);
            return;
        }
    }
    let _ = with_bounded_shape(shape, |shape| {
        let width = (radius / BLUR_LAYERS as f32).max(0.5);
        let weights = layer_weights(radius, radius / 2.0);
        for ring in (1..=BLUR_LAYERS).rev() {
            let grow = radius * ring as f32 / BLUR_LAYERS as f32;
            if let Some(color) = tint(color, opacity * weights[ring - 1])
                && let Some(prim) = outline(shape, grow, color, width)
            {
                out.push(prim);
            }
        }
    });
}

/// Most vertices a vector effect fallback emits edges for. The raster path refuses dense outlines
/// past its drawing budget; the vector refusal path simplifies the same outline to this cap so a
/// soft edge's three bands, an inner-shadow ring and backdrop copies stay bounded.
const MAX_VECTOR_OUTLINE_POINTS: usize = 512;

/// Most edge visits one outline-fill scan may perform. Past it the check is inconclusive and the
/// caller keeps the crisp fill instead of performing unbounded fallback work.
const OUTLINE_FILL_WORK: u64 = 1 << 20;

/// Whether a closed contour actually fills any area under the non-zero or even-odd rules.
/// A retraced contour (out and back along the same path) has zero winding everywhere and no
/// rendered fill, while baseline-crossing lobes with opposite orientation still fill their own
/// interiors. `None` means the work allowance ran out before a conclusion.
fn outline_has_fill(pts: &[[f32; 2]], work: &mut u64) -> Option<bool> {
    if pts.len() < 3 {
        return Some(false);
    }
    let mut ys: Vec<f32> = pts.iter().map(|p| p[1]).filter(|y| y.is_finite()).collect();
    ys.sort_by(f32::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
    if ys.len() < 2 {
        return Some(false);
    }
    for band in ys.windows(2) {
        if *work < pts.len() as u64 {
            return None;
        }
        *work -= pts.len() as u64;
        let y = (band[0] + band[1]) * 0.5;
        let mut crossings: Vec<(f32, i32)> = Vec::new();
        for i in 0..pts.len() {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            if (a[1] <= y && y < b[1]) || (b[1] <= y && y < a[1]) {
                let t = (y - a[1]) / (b[1] - a[1]);
                let x = a[0] + t * (b[0] - a[0]);
                crossings.push((x, if b[1] > a[1] { 1 } else { -1 }));
            }
        }
        if crossings.len() < 2 {
            continue;
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0i32;
        for pair in 0..crossings.len() - 1 {
            winding += crossings[pair].1;
            let span = crossings[pair + 1].0 - crossings[pair].0;
            // Non-zero winding fills when the winding sum is non-zero; even-odd fills between
            // odd and even crossings. Only a positive span is a drawn interval.
            if span > 1e-4 && (winding != 0 || (pair + 1) % 2 == 1) {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// Simplifies a closed outline to at most [`MAX_VECTOR_OUTLINE_POINTS`] vertices while preserving
/// its endpoints and per-bucket vertical extrema (an isolated area peak is kept, unlike uniform
/// stride sampling). Returns `None` when simplification would collapse a nonempty fill, so the
/// caller keeps its geometry-preserving crisp fill instead of a zero-area replacement.
fn bounded_outline(pts: &[[f32; 2]]) -> Option<std::borrow::Cow<'_, [[f32; 2]]>> {
    if pts.len() <= MAX_VECTOR_OUTLINE_POINTS {
        return Some(std::borrow::Cow::Borrowed(pts));
    }
    // Up to four vertices per bucket: first, min-y, max-y, last, emitted in index order.
    let buckets = (MAX_VECTOR_OUTLINE_POINTS / 4).max(1);
    let mut kept: Vec<[f32; 2]> = Vec::with_capacity(MAX_VECTOR_OUTLINE_POINTS);
    let mut last_index = usize::MAX;
    for bucket in 0..buckets {
        let start = bucket * pts.len() / buckets;
        let end = (bucket + 1) * pts.len() / buckets;
        if start >= end {
            continue;
        }
        let mut min_i = start;
        let mut max_i = start;
        for (i, p) in pts.iter().enumerate().take(end).skip(start) {
            if p[1] < pts[min_i][1] {
                min_i = i;
            }
            if p[1] > pts[max_i][1] {
                max_i = i;
            }
        }
        let mut picks = [start, min_i, max_i, end - 1];
        picks.sort_unstable();
        for i in picks {
            if i != last_index {
                kept.push(pts[i]);
                last_index = i;
            }
        }
    }
    if kept.len() < 3 {
        return None;
    }
    let mut work = OUTLINE_FILL_WORK;
    let kept_fills = match outline_has_fill(&kept, &mut work) {
        Some(true) => true,
        Some(false) => match outline_has_fill(pts, &mut work) {
            // Inconclusive or a replaced empty contour that originally rendered fill: retain the
            // crisp geometry.
            Some(false) => false,
            _ => return None,
        },
        None => return None,
    };
    // Bucket boundaries emit the last vertex of one bucket and the first of the next, which on a
    // smooth monotone stretch are one source vertex apart: a near-duplicate whose tiny edge makes
    // the exact miter inset cross itself. Drop points closer than 1e-3 of the outline's larger
    // dimension to the previous kept point, keeping the loop closed.
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
    for &[x, y] in &kept {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let gap = 1e-3 * (max_x - min_x).max(max_y - min_y);
    if gap > 0.0 {
        let mut deduped: Vec<[f32; 2]> = Vec::with_capacity(kept.len());
        for p in kept.iter().copied() {
            if deduped.last().is_none_or(|last| (p[0] - last[0]).hypot(p[1] - last[1]) > gap) {
                deduped.push(p);
            }
        }
        while deduped.len() > 2 && (deduped[0][0] - deduped[deduped.len() - 1][0]).hypot(deduped[0][1] - deduped[deduped.len() - 1][1]) <= gap {
            deduped.pop();
        }
        if deduped.len() < 3 {
            return None;
        }
        // The proximity drop can remove the only peak of a thin contour, leaving collinear points
        // that fill nothing: recheck within the work allowance and keep the pre-dedupe contour
        // when the reduction lost the fill.
        if !kept_fills || matches!(outline_has_fill(&deduped, &mut work), Some(true)) {
            kept = deduped;
        }
    }
    if kept.len() < 3 {
        return None;
    }
    Some(std::borrow::Cow::Owned(kept))
}

/// Runs `f` on a polygon-bounded view of `shape`, or `None` when the outline would collapse.
fn with_bounded_shape<R>(shape: &Shape<'_>, f: impl FnOnce(&Shape<'_>) -> R) -> Option<R> {
    match *shape {
        Shape::Polygon(pts) => {
            let bounded = bounded_outline(pts)?;
            Some(f(&Shape::Polygon(bounded.as_ref())))
        }
        _ => Some(f(shape)),
    }
}

/// A soft edge's cheap vector fallback: inset bands inside the boundary, painted over the fill.
/// The band touching the edge carries the most alpha and deeper bands fade to transparent,
/// approximating a feathered edge. Rasterisation lives in [`filtered_fill`].
fn soft_edge(shape: &Shape<'_>, fill: Rgba, soft: &ChartSoftEdge, out: &mut Vec<Prim>) {
    let radius = length(Some(soft.radius));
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

/// A fill that replaces the crisp solid one when the soft-edge raster is unavailable: the
/// interior inside `radius` is opaque and the feathered ring outside it is painted with quads whose
/// alpha falls towards the boundary, so the edge can be translucent instead of being painted over.
pub(super) fn fallback_fill(shape: &Shape<'_>, fill: Rgba, effects: &ChartEffects) -> Option<Vec<Prim>> {
    if fill[3] == 0 {
        return None;
    }
    let soft = effects.soft_edge.as_ref()?;
    let radius = length(Some(soft.radius));
    // `filtered_fill` treats radius 0 as inactive; the fallback must not replace the fill then.
    if radius <= 0.0 {
        return None;
    }
    let inner = inset_outline(shape, radius)?;
    let mut out = Vec::new();
    match *shape {
        Shape::Rect { .. } => {
            let [x, y] = inner[0];
            let [x2, y2] = inner[2];
            out.push(Prim::Rect { x, y, w: x2 - x, h: y2 - y, fill: Some(fill), stroke: None, radius: 0.0 });
        }
        Shape::Polygon(_) => out.push(Prim::Polygon { pts: inner, fill, stroke: None }),
        Shape::Wedge { .. } => return None,
    }
    let band = radius / SOFT_EDGE_LAYERS as f32;
    for layer in 0..SOFT_EDGE_LAYERS {
        let (outer, inner) = (band * layer as f32, band * (layer + 1) as f32);
        let (Some(outer_pts), Some(inner_pts)) = (inset_outline(shape, outer), inset_outline(shape, inner)) else {
            continue;
        };
        let level = (layer + 1) as f32 / (SOFT_EDGE_LAYERS + 1) as f32;
        let Some(color) = tint(fill, level) else { continue };
        edge_quads(&outer_pts, &inner_pts, color, &mut out);
    }
    Some(out)
}

/// The shape's boundary shrunk by `inset` points, as polygon points. Wedges have no inset ring.
fn inset_outline(shape: &Shape<'_>, inset: f32) -> Option<Vec<[f32; 2]>> {
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let (w, h) = (w - 2.0 * inset, h - 2.0 * inset);
            (w > 0.0 && h > 0.0)
                .then(|| vec![[x + inset, y + inset], [x + inset + w, y + inset], [x + inset + w, y + inset + h], [x + inset, y + inset + h]])
        }
        Shape::Polygon(pts) => {
            if pts.len() < 3 {
                return None;
            }
            let pts = bounded_outline(pts)?;
            inset_polygon(pts.as_ref(), inset)
        }
        Shape::Wedge { .. } => None,
    }
}

/// An inner shadow approximated as a ring of quads along the shape's edges. Only rectangles and
/// polygons have an edge ring; wedges skip it. `blur` (or, when absent, `distance`) sets the ring's
/// thickness; a symmetric ring ignores `direction`.
fn inner_shadow(shape: &Shape<'_>, shadow: &ChartShadow, budget: &mut rasterfx::Budget, out: &mut Vec<Prim>) {
    let base_color = shadow.color.unwrap_or(BLACK);
    let opacity = percent(shadow.alpha);
    let Some(tinted_color) = tint(base_color, opacity) else { return };
    let blur = length(shadow.blur);
    let thickness = blur.max(length(shadow.distance));
    if thickness <= 0.0 {
        return;
    }
    if blur > 0.0 {
        let ShadowOffset { dx, dy, .. } = shadow_offset(shadow, 0.0);
        let pad = blur * 2.0 + dx.abs() + dy.abs() + 1.0;
        let points = shape_outline(shape);
        if rasterfx::try_spend(&points, pad, blur, budget)
            && let Some(prim) =
                rasterfx::coverage(&points, pad).map(|mask| mask.inner_shadow(dx, dy, blur)).and_then(|mask| mask.image(base_color, opacity, None))
        {
            out.push(prim);
            return;
        }
    }
    let color = tinted_color;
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
            if let Some(pts) = bounded_outline(pts)
                && let Some(inner) = inset_polygon(pts.as_ref(), thickness)
            {
                edge_quads(pts.as_ref(), &inner, color, out);
                return;
            }
            // A baseline-crossing area outline has lobed regions whose signed areas cancel, so
            // no single inset polygon represents its ring. Paint the sharp ring from the same
            // containment-preserving coverage raster the blurred path uses.
            if let Some(prim) = rasterfx::sharp_inner_ring(pts, thickness, budget).and_then(|mask| mask.image(base_color, opacity, None)) {
                out.push(prim);
            }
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
fn reflection(shape: &Shape<'_>, fill: Rgba, reflection: &ChartReflection, budget: &mut rasterfx::Budget, out: &mut Vec<Prim>) {
    let size_y = reflection.size_y.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 });
    // A zero-height reflection paints nothing: do not scan-convert or charge the drawing budget.
    if size_y <= 0.0 {
        return;
    }
    let start = reflection.start_alpha.unwrap_or(100).min(100) as f32 / 100.0;
    let end = reflection.end_alpha.unwrap_or(0).min(100) as f32 / 100.0;
    let start_pos = reflection.start_pos.map_or(0.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 0.0 });
    let end_pos = reflection.end_pos.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 });
    let distance = length(reflection.distance);
    let blur = length(reflection.blur);
    if blur > 0.0 {
        // Mirror the shape's own coverage first (so distance, height and fade are measured from
        // the shape), then surround the mirror with blur padding and blur that padded mask.
        let points = shape_outline(shape);
        let pad = blur * 2.0 + distance + 1.0;
        if rasterfx::try_spend(&points, pad, blur, budget)
            && let Some(base) = rasterfx::coverage(&points, 0.0)
        {
            let mirrored = base.reflected(size_y, start, end, start_pos, end_pos, distance);
            if mirrored.h > 0
                && let Some(prim) = mirrored.padded(blur * 2.0 + 1.0).map(|padded| padded.blurred(blur)).and_then(|mask| mask.image(fill, 1.0, None))
            {
                out.push(prim);
                return;
            }
        }
    }
    match *shape {
        Shape::Rect { x, y, w, h } => {
            let height = h * size_y;
            if height <= 0.0 || w <= 0.0 || !height.is_finite() {
                return;
            }
            let slice = height / REFLECTION_SLICES as f32;
            for i in 0..REFLECTION_SLICES {
                let Some(color) = tint(fill, reflection_opacity(start, end, start_pos, end_pos, i)) else { continue };
                out.push(Prim::Rect { x, y: y + h + distance + i as f32 * slice, w, h: slice, fill: Some(color), stroke: None, radius: 0.0 });
            }
        }
        Shape::Polygon(pts) => {
            let Some(pts) = bounded_outline(pts) else { return };
            reflection_strips(&pts, fill, size_y, distance, start, end, start_pos, end_pos, out);
        }
        Shape::Wedge { .. } => {
            let pts = shape_outline(shape);
            reflection_strips(&pts, fill, size_y, distance, start, end, start_pos, end_pos, out);
        }
    }
}

/// Emits the mirrored fading strips of a polygon or wedge outline.
#[allow(clippy::too_many_arguments)]
fn reflection_strips(
    pts: &[[f32; 2]],
    fill: Rgba,
    size_y: f32,
    distance: f32,
    start: f32,
    end: f32,
    start_pos: f32,
    end_pos: f32,
    out: &mut Vec<Prim>,
) {
    let (top, bottom) = y_extent(pts);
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
        let Some(color) = tint(fill, reflection_opacity(start, end, start_pos, end_pos, i)) else { continue };
        out.push(Prim::Polygon { pts: clipped, fill: color, stroke: None });
    }
}

/// The fade fraction at position `t` (0–1 down the reflection): `start` alpha before `start_pos`,
/// `end` alpha after `end_pos`, and linear between them. Matches the SVG gradient stops.
pub(super) fn reflection_fade(t: f32, start: f32, end: f32, start_pos: f32, end_pos: f32) -> f32 {
    let p = start_pos.clamp(0.0, 1.0);
    let q = end_pos.clamp(0.0, 1.0).max(p);
    if t <= p {
        start
    } else if t >= q {
        end
    } else {
        start + (end - start) * ((t - p) / (q - p))
    }
}

/// The fade fraction of reflection strip `index`, at the strip's midpoint.
fn reflection_opacity(start: f32, end: f32, start_pos: f32, end_pos: f32, index: usize) -> f32 {
    let t = (index as f32 + 0.5) / REFLECTION_SLICES as f32;
    reflection_fade(t, start, end, start_pos, end_pos)
}

/// The shape's boundary as polygon points; wedges are sampled along both arcs and radial edges.
pub(super) fn shape_outline(shape: &Shape<'_>) -> Vec<[f32; 2]> {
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
    let rotation = match base {
        Prim::Text { rotation, .. } if rotation.is_finite() => *rotation,
        _ => 0.0,
    };
    let ShadowOffset { dx, dy, .. } = shadow_offset(shadow, rotation);
    let length = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = if length > 1e-6 {
        (dx / length, dy / length)
    } else {
        // A blur-only shadow has no distance, but its fan still follows the requested direction.
        let degrees =
            shadow.align.as_deref().and_then(align_direction).or_else(|| shadow.direction.filter(|v| v.is_finite())).unwrap_or(0.0).to_radians();
        let rotation = if shadow.rotate_with_shape.unwrap_or(true) { rotation } else { 0.0 };
        let (sin, cos) = (degrees + rotation).sin_cos();
        if cos.is_nan() { (0.0, 1.0) } else { (cos, sin) }
    };
    if blur <= 0.0 {
        if let Some(color) = tint(color, opacity) {
            out.push(text_copy(base, distance * ux, distance * uy, color));
        }
        return;
    }
    // Outermost (faintest) first, so the copies build up towards the text. `sigma = blur / 2`
    // puts the requested radius at two standard deviations; this is a layer stack, not a raster
    // blur.
    let weights = layer_weights(blur, blur / 2.0);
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
        let mut budget = rasterfx::Budget::default();
        let mut out = backdrop(&rect(), FILL, effects, &mut budget, false);
        let mut soft_edge_applied = false;
        let filtered = filtered_fill(&rect(), FILL, effects, &mut budget, &mut soft_edge_applied);
        let fill_filter = if soft_edge_applied {
            FillFilter::Rasterised { soft_edge: true }
        } else if filtered.is_some() {
            FillFilter::Rasterised { soft_edge: false }
        } else {
            FillFilter::Unavailable
        };
        if let Some(fill) = filtered {
            out.push(fill);
        }
        out.extend(overlay(&rect(), FILL, effects, &mut budget, fill_filter));
        out
    }

    fn image_size(p: &Prim) -> Option<(f32, f32, f32, f32)> {
        match *p {
            Prim::Image { x, y, w, h, .. } => Some((x, y, w, h)),
            _ => None,
        }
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
    fn shadow_blur_emits_one_raster_layer_around_the_offset_copy() {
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
        assert_eq!(out.len(), 1, "one raster shadow: {out:?}");
        let (x, y, w, h) = image_size(&out[0]).expect("a raster shadow layer");
        assert!(w > 40.0 && h > 30.0, "padded for the blur: {w}x{h}");
        assert!(x < 0.0 && y < 20.0, "the layer is padded around the cleared shape: {x},{y}");
    }

    #[test]
    fn shadow_align_changes_the_offset() {
        let shadow = |align: &str| ChartShadow {
            color: Some([0, 0, 0, 255]),
            alpha: Some(100),
            distance: Some(6.0),
            direction: Some(0.0),
            align: Some(align.into()),
            ..Default::default()
        };
        let mut budget = rasterfx::Budget::default();
        let right = backdrop(&rect(), FILL, &ChartEffects { outer_shadow: Some(shadow("r")), ..Default::default() }, &mut budget, false);
        let left = backdrop(&rect(), FILL, &ChartEffects { outer_shadow: Some(shadow("l")), ..Default::default() }, &mut budget, false);
        let (rx, _, _, _, _) = rect_prim(&right[0]).expect("right copy");
        let (lx, _, _, _, _) = rect_prim(&left[0]).expect("left copy");
        assert!((rx - 16.0).abs() < 0.01, "align=r points right: {rx}");
        assert!((lx - 4.0).abs() < 0.01, "align=l points left: {lx}");
    }

    #[test]
    fn shadow_rotation_turns_the_offset_with_the_text() {
        let effects = ChartEffects {
            outer_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                alpha: Some(100),
                distance: Some(5.0),
                direction: Some(0.0),
                rotate_with_shape: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut base = Prim::Text {
            role: "title".into(),
            format: Box::new(gridcraft_model::ChartTextFormat { effects, ..Default::default() }),
            x: 0.0,
            y: 0.0,
            text: "Hi".into(),
            size: 12.0,
            color: [0, 0, 0, 255],
            bold: false,
            align: crate::HAlign::Center,
            valign: crate::VAlign::Top,
            rotation: std::f32::consts::FRAC_PI_2,
        };
        let out = text_effects(&base);
        let Prim::Text { x, y, .. } = &out[0] else { panic!("a shifted copy") };
        assert!(x.abs() < 0.01 && (y - 5.0).abs() < 0.01, "quarter turn takes the offset down: {x},{y}");
        if let Prim::Text { rotation, .. } = &mut base {
            *rotation = 0.0;
        }
        let unrotated = text_effects(&base);
        let Prim::Text { x, y, .. } = &unrotated[0] else { panic!("a shifted copy") };
        assert!((x - 5.0).abs() < 0.01 && y.abs() < 0.01, "without rotation it points right: {x},{y}");
    }

    #[test]
    fn glow_emits_a_true_blur_layer() {
        let effects =
            ChartEffects { glow: Some(ChartGlow { color: Some([255, 0, 0, 255]), alpha: Some(50), radius: Some(6.0) }), ..Default::default() };
        let out = prims(&effects);
        assert_eq!(out.len(), 1, "one raster glow: {out:?}");
        let (_, _, w, h) = image_size(&out[0]).expect("a raster glow layer");
        assert!(w > 40.0 + 6.0 && h > 30.0 + 6.0, "the raster grows by the blur: {w}x{h}");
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
    fn bounding_an_outline_preserves_an_isolated_area_peak() {
        // 600-category area with a zero baseline and its only peak at index 1: fixed-stride
        // sampling (stride 3) discarded the peak and collapsed the fallback fill.
        let mut pts: Vec<[f32; 2]> = (0..600).map(|i| [i as f32, if i == 1 { 10.0 } else { 40.0 }]).collect();
        pts.extend((0..600).rev().map(|i| [i as f32, 40.0]));
        let bounded = bounded_outline(&pts).expect("the peak keeps the fill nonempty");
        assert!(bounded.len() <= MAX_VECTOR_OUTLINE_POINTS, "bounded length {}", bounded.len());
        assert!(bounded.iter().any(|q| (q[1] - 10.0).abs() < 1e-3), "the isolated peak survives simplification");
        let mut work = OUTLINE_FILL_WORK;
        assert_eq!(outline_has_fill(&bounded, &mut work), Some(true), "the sampled outline still renders a fill");
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 1.0 }), ..Default::default() };
        assert!(
            fallback_fill(&Shape::Polygon(&pts), FILL, &soft).is_none(),
            "a zero-width retraced tail has no containment-preserving inset, so the caller keeps the crisp fill"
        );
    }

    #[test]
    fn collapsed_polygon_insets_are_rejected() {
        // Inset past half the rectangle's width/height inverts every offset edge but keeps a
        // positive signed area and passes the vertex/midpoint containment checks.
        let outline = [[0.0, 0.0], [300.0, 0.0], [300.0, 200.0], [0.0, 200.0]];
        assert!(inset_polygon(&outline, 10.0).is_some(), "a normal inset stays valid");
        assert!(inset_polygon(&outline, 175.0).is_none(), "an inset through collapse is refused");
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 175.0 }), ..Default::default() };
        assert!(fallback_fill(&Shape::Polygon(&outline), FILL, &soft).is_none(), "the caller keeps the crisp fill");
    }

    #[test]
    fn zero_radius_soft_edge_fallback_does_not_replace_the_fill() {
        let outline = [[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [0.0, 50.0]];
        for radius in [0.0, -1.0, f32::NAN] {
            let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius }), ..Default::default() };
            assert!(fallback_fill(&rect(), FILL, &soft).is_none(), "rectangle radius {radius} is inactive");
            assert!(fallback_fill(&Shape::Polygon(&outline), FILL, &soft).is_none(), "polygon radius {radius} is inactive");
        }
    }

    #[test]
    fn concave_area_insets_stay_inside_the_original_fill() {
        // A wide area strip whose top boundary dips into a reflex notch: a centroid contraction
        // moves the notch apex upward, outside the fill.
        let pts = [[0.0, 0.0], [2500.0, 100.0], [5000.0, 0.0], [5000.0, 110.0], [0.0, 110.0]];
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        let out = fallback_fill(&Shape::Polygon(&pts), FILL, &soft).expect("the concave strip still has a valid inset");
        let top = |x: f32| if x <= 2500.0 { x / 25.0 } else { (5000.0 - x) / 25.0 };
        for prim in &out {
            let Prim::Polygon { pts: poly, .. } = prim else { panic!("area fallback polygon: {prim:?}") };
            assert!(
                poly.iter().all(|&[x, y]| (0.0..=5000.0).contains(&x) && y >= top(x) - 1e-3 && y <= 110.0 + 1e-3),
                "fallback vertex outside the original fill: {poly:?}"
            );
        }
        let Prim::Polygon { pts: inner, .. } = &out[0] else { panic!("interior fill first") };
        assert!(inner.iter().any(|&[x, y]| (x - 2500.0).abs() < 1.0 && y >= 100.0), "the notch apex moves inward, never outward: {inner:?}");

        // A notch narrower than the inset cannot be offset safely: the caller keeps crisp geometry.
        let thin = [[0.0, 0.0], [50.0, 10.0], [100.0, 0.0], [100.0, 12.0], [0.0, 12.0]];
        assert!(fallback_fill(&Shape::Polygon(&thin), FILL, &soft).is_none(), "an inset that would cross the original boundary returns None");
    }

    #[test]
    fn bounded_outline_keeps_baseline_crossing_lobes_whose_signed_areas_cancel() {
        // Two equal and opposite area lobes: signed area cancels, but both lobes are visibly
        // filled, so the simplification must not be mistaken for a collapsed outline.
        let mut offsets: Vec<f32> = (0..300).map(|i| 10.0 + (i % 9) as f32).collect();
        offsets.extend(offsets.iter().rev().map(|v| -v).collect::<Vec<_>>());
        let mut pts: Vec<[f32; 2]> = offsets.iter().enumerate().map(|(i, &o)| [i as f32, 100.0 + o]).collect();
        pts[1][1] += 0.25;
        pts.extend((0..600).rev().map(|i| [i as f32, 100.0]));
        let mut work = OUTLINE_FILL_WORK;
        assert_eq!(outline_has_fill(&pts, &mut work), Some(true), "the original outline has two filled lobes");
        let bounded = bounded_outline(&pts).expect("baseline-crossing lobes are not a collapsed fill");
        assert_eq!(outline_has_fill(&bounded, &mut work), Some(true), "both lobes survive simplification");
        let mut out = Vec::new();
        let mut budget = rasterfx::Budget::default();
        let shadow = ChartShadow { alpha: Some(100), distance: Some(2.0), direction: Some(0.0), ..Default::default() };
        outer_shadow(&Shape::Polygon(&pts), &shadow, &mut budget, &mut out);
        assert!(!out.is_empty(), "the sharp outer shadow survives baseline-crossing simplification");
    }

    #[test]
    fn outline_fill_scan_is_work_bounded_on_a_huge_retraced_contour() {
        // 16,384-category rising series with an all-zero second series: top and reversed baseline
        // coincide, so the scan cannot find fill and must stop at the work allowance instead of
        // visiting hundreds of millions of edges.
        let base: Vec<[f32; 2]> = (0..16_384).map(|i| [i as f32, i as f32 * 0.01]).collect();
        let mut pts = base.clone();
        pts.extend(base.iter().rev().copied());
        let mut work = OUTLINE_FILL_WORK;
        assert_eq!(outline_has_fill(&pts, &mut work), None, "the quadratic scan reports inconclusive at the allowance");
        assert!(bounded_outline(&pts).is_none(), "an inconclusive fill check retains the crisp fill");
    }

    #[test]
    fn bounded_outline_rejects_a_retraced_replacement_without_a_rendered_fill() {
        // Stacked-area outline with one visible lobe at top[4]; simplifying drops the bump and
        // leaves top/rev-base retracing each other, which renders no fill.
        let base: Vec<[f32; 2]> =
            (0..640).map(|i| [8.0 * i as f32, if i < 320 { 8.0 * i as f32 } else { 2560.0 + 4.0 * (i - 320) as f32 }]).collect();
        let mut top = base.clone();
        top[4][1] -= 16.0;
        let mut pts = top.clone();
        pts.extend(base.iter().rev().copied());
        let mut work = OUTLINE_FILL_WORK;
        assert_eq!(outline_has_fill(&pts, &mut work), Some(true), "the unsimplified outline contains the lobe");
        assert!(bounded_outline(&pts).is_none(), "a simplified retrace with no rendered fill is refused");
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 1.0 }), ..Default::default() };
        assert!(
            fallback_fill(&Shape::Polygon(&pts), FILL, &soft).is_none(),
            "the caller keeps the crisp fill when the replacement would lose the lobe"
        );
    }

    #[test]
    fn bounded_outline_keeps_a_filled_peak_the_proximity_dedupe_would_drop() {
        // 2,000 categories whose only peak sits one sample from its neighbour: the bucketed contour
        // keeps the peak, but dropping points closer than 1e-3 of the width removes it and leaves
        // collinear points that fill nothing.
        let mut pts: Vec<[f32; 2]> = (0..2000).map(|i| [2.5 * i as f32, if i == 1 { 99.0 } else { 100.0 }]).collect();
        pts.extend((0..2000).rev().map(|i| [2.5 * i as f32, 100.0]));
        let mut work = OUTLINE_FILL_WORK;
        assert_eq!(outline_has_fill(&pts, &mut work), Some(true), "the original outline has a thin filled peak");
        let bounded = bounded_outline(&pts).expect("the peak keeps the fill nonempty");
        let mut work = OUTLINE_FILL_WORK;
        assert_eq!(outline_has_fill(&bounded, &mut work), Some(true), "the simplified outline still renders a fill");
    }

    #[test]
    fn dense_polygon_backdrop_fallbacks_bound_their_vector_copies() {
        let pts: Vec<[f32; 2]> = (0..20_000)
            .map(|i| {
                let a = i as f32 / 20_000.0 * std::f32::consts::TAU;
                [40.0 + 30.0 * a.cos(), 40.0 + 30.0 * a.sin()]
            })
            .collect();
        let shape = Shape::Polygon(&pts);
        let huge_radius = 100_000.0;
        let bounded = |out: &[Prim]| out.iter().all(|p| matches!(p, Prim::Polygon { pts, .. } if pts.len() <= MAX_VECTOR_OUTLINE_POINTS + 4));
        let mut out = Vec::new();
        let mut budget = rasterfx::Budget::default();
        glow(&shape, FILL, &ChartGlow { radius: Some(huge_radius), ..Default::default() }, &mut budget, &mut out, false);
        assert!(!out.is_empty() && bounded(&out), "glow vector rings are bounded: {} prims", out.len());
        let mut out = Vec::new();
        let mut budget = rasterfx::Budget::default();
        outer_shadow(&shape, &ChartShadow { blur: Some(huge_radius), ..Default::default() }, &mut budget, &mut out);
        assert!(!out.is_empty() && bounded(&out), "outer-shadow vector copies are bounded: {} prims", out.len());
        let mut out = Vec::new();
        let mut budget = rasterfx::Budget::default();
        reflection(&shape, FILL, &ChartReflection { blur: Some(huge_radius), distance: Some(2.0), ..Default::default() }, &mut budget, &mut out);
        assert!(!out.is_empty() && bounded(&out), "reflection vector strips are bounded: {} prims", out.len());
    }

    #[test]
    fn zero_height_reflection_does_not_charge_the_raster_budget() {
        let shape = Shape::Rect { x: 0.0, y: 0.0, w: 480.0, h: 320.0 };
        let mut budget = rasterfx::Budget::default();
        let before = budget.remaining();
        let mut out = Vec::new();
        reflection(&shape, FILL, &ChartReflection { size_y: Some(0.0), blur: Some(30.0), ..Default::default() }, &mut budget, &mut out);
        assert!(out.is_empty(), "a zero-height reflection paints nothing");
        assert_eq!(budget.remaining(), before, "a zero-height reflection spends no raster work");
    }

    #[test]
    fn dense_polygon_vector_fallbacks_bound_their_edge_quads() {
        // A 20,000-vertex circle: three soft-edge bands would emit 60,000 quads without sampling.
        let pts: Vec<[f32; 2]> = (0..20_000)
            .map(|i| {
                let a = i as f32 / 20_000.0 * std::f32::consts::TAU;
                [40.0 + 30.0 * a.cos(), 40.0 + 30.0 * a.sin()]
            })
            .collect();
        let shape = Shape::Polygon(&pts);
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        let out = fallback_fill(&shape, FILL, &soft).expect("polygon fallback");
        assert!(out.len() <= 1 + SOFT_EDGE_LAYERS * MAX_VECTOR_OUTLINE_POINTS, "bounded soft-edge fallback: {} prims", out.len());
        assert!(out.iter().skip(1).all(|p| matches!(p, Prim::Polygon { pts, .. } if pts.len() == 4)), "each band is one quad per sampled edge");
        let mut ring = Vec::new();
        let mut budget = rasterfx::Budget::default();
        inner_shadow(&shape, &ChartShadow { alpha: Some(60), distance: Some(2.0), ..Default::default() }, &mut budget, &mut ring);
        assert!(ring.len() <= MAX_VECTOR_OUTLINE_POINTS, "bounded inner-shadow ring: {} prims", ring.len());
        assert!(!ring.is_empty(), "the inner-shadow ring still draws");
    }

    #[test]
    fn soft_edge_replaces_the_fill_with_a_feathered_raster() {
        let effects = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        let out = prims(&effects);
        assert_eq!(out.len(), 1, "one feathered fill image: {out:?}");
        assert!(image_size(&out[0]).is_some(), "the soft edge is a raster layer");
        assert!(matches!(&out[0], Prim::Image { fallback: Some(_), .. }), "a replacement fill carries its solid fallback");
        // Without a raster replacement the vector band fallback still exists for huge shapes.
        assert_eq!(prims(&ChartEffects { inner_shadow: None, ..Default::default() }).len(), 0);
    }

    #[test]
    fn sharp_inner_shadow_survives_baseline_crossing_area_lobes() {
        // Two opposite-area lobes whose signed areas cancel: no single inset polygon represents
        // the contour, but the sharp inner shadow must still paint inside the fill.
        let mut offsets: Vec<f32> = (0..100).map(|i| 10.0 + (i % 9) as f32).collect();
        offsets.extend(offsets.clone().iter().rev().map(|value| -value));
        let mut pts: Vec<[f32; 2]> = offsets.iter().enumerate().map(|(i, &o)| [i as f32 * 2.0, 100.0 + o]).collect();
        pts.extend((0..offsets.len()).rev().map(|i| [i as f32 * 2.0, 100.0]));
        let mut out = Vec::new();
        let mut budget = rasterfx::Budget::default();
        let shadow = ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(60), distance: Some(3.0), ..Default::default() };
        inner_shadow(&Shape::Polygon(&pts), &shadow, &mut budget, &mut out);
        assert_eq!(out.len(), 1, "baseline-crossing lobes keep their sharp inner shadow: {out:?}");
        assert!(matches!(&out[0], Prim::Image { fallback: None, .. }), "a crisp raster ring, not a solid fill: {out:?}");
    }

    #[test]
    fn sharp_inner_shadow_shades_pixels_beside_a_narrow_notch() {
        // Top edge at 0 with a narrow V notch down to 30 at category 20, baseline at 40: no
        // single inset polygon fits, so the raster ring handles the contour. A thickness of 4
        // samples only beyond the notch, so pixel (18, 15) beside it used to stay blank.
        let mut pts: Vec<[f32; 2]> = (0..100).map(|i| [i as f32, if i == 20 { 30.0 } else { 0.0 }]).collect();
        pts.extend((0..100).rev().map(|i| [i as f32, 40.0]));
        let mut out = Vec::new();
        let mut budget = rasterfx::Budget::default();
        let shadow = ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(60), distance: Some(4.0), ..Default::default() };
        inner_shadow(&Shape::Polygon(&pts), &shadow, &mut budget, &mut out);
        let [prim] = out.as_slice() else { panic!("one raster inner shadow: {out:?}") };
        let Prim::Image { x, y, data, .. } = prim else { panic!("an image layer: {prim:?}") };
        let decoded = image::load_from_memory(data).expect("PNG").to_rgba8();
        let alpha_at = |cx: f32, cy: f32| {
            let (px, py) = ((cx - x) as u32, (cy - y) as u32);
            decoded.get_pixel(px, py)[3]
        };
        assert!(alpha_at(18.5, 15.5) > 100, "the shadow reaches the pixel beside the notch: {}", alpha_at(18.5, 15.5));
        assert_eq!(alpha_at(60.5, 20.5), 0, "a pixel far from the outline stays clear");
    }

    #[test]
    fn inner_shadow_blur_is_a_raster_layer() {
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(60), blur: Some(3.0), ..Default::default() }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), 1, "one raster inner shadow: {out:?}");
        assert!(image_size(&out[0]).is_some());
        assert!(matches!(&out[0], Prim::Image { fallback: None, .. }), "an inner-shadow overlay must not become a solid fallback");
    }

    #[test]
    fn inner_shadow_without_blur_keeps_the_edge_ring() {
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(60), distance: Some(3.0), ..Default::default() }),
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
        let mut budget = rasterfx::Budget::default();
        let poly = backdrop(&Shape::Polygon(&poly_pts), [0, 0, 0, 255], &effects, &mut budget, false);
        assert!(!poly.is_empty(), "polygon reflection emits mirrored strips");
        for p in &poly {
            let Prim::Polygon { pts, .. } = p else { panic!("a mirrored polygon strip: {p:?}") };
            assert!(pts.len() >= 3);
            assert!(pts.iter().all(|q| q[1] >= 10.0 - 0.01), "below the bottom edge: {pts:?}");
        }

        let wedge = Shape::Wedge { cx: 20.0, cy: 20.0, r_outer: 10.0, r_inner: 0.0, a0: 0.0, a1: std::f32::consts::PI };
        let wedge_out = backdrop(&wedge, [0, 0, 0, 255], &effects, &mut budget, false);
        assert!(!wedge_out.is_empty(), "wedge reflection emits mirrored strips");
        for p in &wedge_out {
            let Prim::Polygon { pts, .. } = p else { panic!("a mirrored wedge strip: {p:?}") };
            assert!(pts.len() >= 3);
            assert!(pts.iter().all(|q| q[1] >= 30.0 - 0.01), "below the wedge's bottom: {pts:?}");
        }
    }

    #[test]
    fn blur_and_soft_edge_compose_into_one_raster() {
        let effects = ChartEffects {
            blur: Some(gridcraft_model::ChartBlur { radius: 3.0 }),
            soft_edge: Some(ChartSoftEdge { radius: 4.0 }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.iter().filter(|p| image_size(p).is_some()).count(), 1, "one composed mask: {out:?}");
        assert!(!out.iter().any(|p| rect_prim(p).is_some()), "no sharp soft-edge bands over the blur: {out:?}");
        let image = out.iter().find(|p| image_size(p).is_some()).expect("composed image");
        assert!(
            matches!(image, Prim::Image { clip: None, fallback_clip: Some(_), .. }),
            "the padded blur is unclipped while the crisp fallback keeps the original outline: {image:?}"
        );
    }

    #[test]
    fn composed_blur_and_soft_edge_charges_both_convolutions() {
        let effects = ChartEffects {
            blur: Some(gridcraft_model::ChartBlur { radius: 3.0 }),
            soft_edge: Some(ChartSoftEdge { radius: 4.0 }),
            ..Default::default()
        };
        let shape = rect();
        let points = shape_outline(&shape);
        let pad = 3.0 * 2.0 + 4.0 * 2.0 + 1.0;
        let first = rasterfx::blur_cost(&points, pad, 3.0).expect("blur cost");
        let second = rasterfx::blur_cost(&points, pad, 4.0).expect("soft-edge cost");
        let single = first.max(second);
        let pair = first + second;
        assert!(pair > single + 1, "two convolutions cost more than one");
        // Leave room for one blur at the larger radius but not for both.
        let mut budget = rasterfx::Budget::default();
        assert!(budget.spend(rasterfx::MAX_DRAWING_WORK - (single + 1)));
        let before = budget.remaining();
        let mut soft_edge_applied = false;
        assert!(
            filtered_fill(&shape, FILL, &effects, &mut budget, &mut soft_edge_applied).is_none(),
            "the composed filter is refused when only one of its two blurs fits the allowance"
        );
        assert!(!soft_edge_applied);
        assert_eq!(budget.remaining(), before, "the refused composed filter spends nothing");
    }

    #[test]
    fn reflection_stop_positions_control_the_vector_strip_fade() {
        let effects = ChartEffects {
            reflection: Some(ChartReflection { start_pos: Some(25.0), end_pos: Some(75.0), distance: Some(2.0), ..Default::default() }),
            ..Default::default()
        };
        let out = prims(&effects);
        let alphas: Vec<u8> = out.iter().filter_map(|p| rect_prim(p).map(|(_, _, _, _, c)| c[3])).collect();
        // Strips past end_pos (75%) fade to the end alpha (0), so only the first six remain.
        assert_eq!(alphas.len(), 6, "strips after end_pos are fully transparent: {alphas:?}");
        assert_eq!((alphas[0], alphas[1]), (255, 255), "before start_pos the start alpha holds: {alphas:?}");
        assert!(alphas[1] > alphas[2] && alphas[2] > alphas[3], "the fade starts only inside the stop range: {alphas:?}");
        // Defaults (0%–100%) spread the fade across the whole reflection instead.
        let fallback = ChartEffects { reflection: Some(ChartReflection { distance: Some(2.0), ..Default::default() }), ..Default::default() };
        let full: Vec<u8> = prims(&fallback).iter().filter_map(|p| rect_prim(p).map(|(_, _, _, _, c)| c[3])).collect();
        assert!(full[0] < alphas[0], "the default fade starts at the top: {full:?}");
        assert!(full.len() >= alphas.len(), "the default fade runs further: {full:?}");
    }

    #[test]
    fn shape_blur_is_a_raster_layer() {
        let effects = ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 5.0 }), ..Default::default() };
        let out = prims(&effects);
        assert_eq!(out.len(), 1, "the blurred fill replaces the crisp shape: {out:?}");
        let (_, _, w, h) = image_size(&out[0]).expect("a blurred fill image");
        assert!(w >= 40.0 && h >= 30.0);
        assert!(matches!(&out[0], Prim::Image { fallback_clip: Some(_), .. }), "the fallback keeps the original outline, not the padded box");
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
            let mut budget = rasterfx::Budget::default();
            let out = backdrop(&shape, [0, 0, 0, 255], &effects, &mut budget, false);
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

    /// The alpha-weighted centroid of a raster layer in chart coordinates, and its box.
    fn alpha_centroid(image: &Prim) -> (f32, f32) {
        let Prim::Image { x, y, data, .. } = image else { panic!("an image: {image:?}") };
        let decoded = image::load_from_memory(data).expect("PNG").to_rgba8();
        let (mut sum, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64);
        for (px, py, pixel) in decoded.enumerate_pixels() {
            let a = f64::from(pixel[3]);
            sum += a;
            sx += a * (px as f64 + 0.5);
            sy += a * (py as f64 + 0.5);
        }
        assert!(sum > 0.0, "the layer has visible pixels");
        ((f64::from(*x) + sx / sum) as f32, (f64::from(*y) + sy / sum) as f32)
    }

    #[test]
    fn outer_shadow_blur_offsets_the_shape_once() {
        let effects = ChartEffects {
            outer_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                alpha: Some(100),
                distance: Some(5.0),
                direction: Some(0.0),
                blur: Some(10.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = prims(&effects);
        assert_eq!(out.len(), 1, "one raster shadow: {out:?}");
        let (cx, cy) = alpha_centroid(&out[0]);
        // The rectangle's centre is (30, 35); a 5 pt right shadow moves it to 35, not 40.
        assert!((cx - 35.0).abs() < 1.5, "shadow centroid x is offset once: {cx}");
        assert!((cy - 35.0).abs() < 1.5, "shadow centroid y is unchanged: {cy}");
    }

    #[test]
    fn blurred_reflection_distance_is_measured_from_the_shape() {
        let reflection = |distance: f32| ChartEffects {
            reflection: Some(ChartReflection { distance: Some(distance), size_y: Some(50.0), blur: Some(10.0), ..Default::default() }),
            ..Default::default()
        };
        let mut budget = rasterfx::Budget::default();
        let near = backdrop(&rect(), FILL, &reflection(4.0), &mut budget, false);
        let mut budget = rasterfx::Budget::default();
        let far = backdrop(&rect(), FILL, &reflection(30.0), &mut budget, false);
        assert_eq!((near.len(), far.len()), (1, 1), "each reflection is one raster layer");
        let (_, ny, nw, nh) = image_size(&near[0]).expect("near reflection image");
        let (_, fy, fw, fh) = image_size(&far[0]).expect("far reflection image");
        assert!((nw - fw).abs() < 0.01 && (nh - fh).abs() < 0.01, "distance does not scale the reflected shape: {nw}x{nh} vs {fw}x{fh}");
        assert!((fy - ny - 26.0).abs() < 0.01, "distance 4 vs 30 moves the layer by 26 points, not twice: {ny} vs {fy}");
        // The rectangle's bottom is y=50, so a 4 pt gap begins at 54; the 21 pt blur padding
        // around the mirrored half-height shape (16 px) starts 21 points earlier.
        assert!((ny - 34.0).abs() <= 1.0, "the reflected shape starts 4 pt below the rectangle: {ny}");
        assert!((nh - 58.0).abs() <= 2.0, "half the shape's height plus the blur padding: {nh}");
    }

    #[test]
    fn fallback_soft_edge_fill_is_feathered_not_painted_over_solid() {
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        let out = fallback_fill(&rect(), FILL, &soft).expect("a rectangle has an inset interior");
        match &out[0] {
            Prim::Rect { x, y, fill: Some(fill), .. } => {
                assert_eq!(*fill, FILL);
                assert!((*x - 14.0).abs() < 0.01 && (*y - 24.0).abs() < 0.01, "interior is inset by the radius");
            }
            other => panic!("interior fill is not a rectangle: {other:?}"),
        }
        let bands = &out[1..];
        assert!(!bands.is_empty(), "the ring has feathered bands");
        for band in bands {
            match band {
                Prim::Polygon { fill, .. } => assert!(fill[3] < FILL[3], "a ring band is translucent: {fill:?}"),
                other => panic!("a band is not a polygon: {other:?}"),
            }
        }
    }

    #[test]
    fn soft_edge_bands_skip_non_solid_fills_but_keep_inner_shadows() {
        let soft = ChartEffects { soft_edge: Some(ChartSoftEdge { radius: 4.0 }), ..Default::default() };
        let mut budget = rasterfx::Budget::default();
        assert!(
            overlay(&rect(), FILL, &soft, &mut budget, FillFilter::Skipped).is_empty(),
            "a picture, pattern or gradient fill keeps its crisp edges without solid-colour bands"
        );
        assert!(
            !overlay(&rect(), FILL, &soft, &mut budget, FillFilter::Unavailable).is_empty(),
            "a solid fill whose soft edge could not rasterise still gets the fallback bands"
        );
        assert!(
            overlay(&rect(), FILL, &soft, &mut budget, FillFilter::Rasterised { soft_edge: true }).is_empty(),
            "a rasterised soft edge needs no vector bands"
        );
        let both = ChartEffects {
            inner_shadow: Some(ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(60), distance: Some(3.0), ..Default::default() }),
            soft_edge: Some(ChartSoftEdge { radius: 4.0 }),
            ..Default::default()
        };
        let inner_only = overlay(&rect(), FILL, &both, &mut budget, FillFilter::Skipped);
        assert!(!inner_only.is_empty(), "an inner shadow still paints over a non-solid fill");
        assert!(inner_only.iter().all(|p| matches!(p, Prim::Polygon { fill: [0, 0, 0, _], .. })), "only the inner shadow ring: {inner_only:?}");
    }

    /// A permitted blur of 1024 points is three times the raster kernel's 512-point reach:
    /// without normalizing radius and sigma together, the outer layers would all sample the
    /// kernel's clamped tail and share one weight instead of continuing to fall off.
    #[test]
    fn blur_weights_keep_falling_beyond_the_kernel_reach() {
        let weights = layer_weights(1024.0, 512.0);
        for pair in weights.windows(2) {
            assert!(pair[0] > pair[1], "weights must decrease outwards: {weights:?}");
        }
        let sum: f32 = weights.iter().sum();
        assert!((sum - 1.0).abs() < 1e-4, "normalized weights sum to 1: {sum}");
    }
}
