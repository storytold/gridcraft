//! Gradient fills tessellated into solid [`Prim`]s.
//!
//! Every renderer (screen, PDF, SVG) paints the same primitive list, so a linear gradient is
//! drawn by splitting the filled area into [`BANDS`] strips perpendicular to its angle and giving
//! each strip the colour the gradient has at its midpoint. No renderer needs gradient support.
//!
//! Shapes this module cannot band:
//! - **Text** is one `Prim::Text` with a single colour, so a text gradient keeps the solid
//!   fallback (the role's `color`).
//! - **Pie/doughnut sectors** are banded as their sector polygon clipped by the gradient slabs.
//! - **Other non-rectangular prims** (funnels, radar/tree-map polygons) stay on their solid
//!   series colour; rectangles (surfaces, columns/bars), area strips and pie/doughnut sectors
//!   are the shapes banded here.
//! - **Non-linear gradient paths** (`Circle`/`Rect`/`Shape`) have no linear angle to tessellate;
//!   the caller falls back to its solid fill.
//!
//! Angles follow the chart's y-down coordinates: 0° runs left→right, 90° bottom→top.

use gridcraft_model::{ChartGradient, ChartGradientPath, ChartGradientStop};

use super::frame::Bx;
use super::{Prim, Rgba};

/// Bands per gradient: enough for a visible ramp without flooding the primitive list.
pub(crate) const BANDS: usize = 28;
/// An area strip is sampled to at most this many segments before band clipping, bounding
/// `BANDS × segments` fragment polygons.
const AREA_SEGMENTS: usize = 96;
const EPS: f32 = 1e-4;

/// The gradient's bands for `rect`, followed by `existing_prims` (a border/label that must stay
/// on top). Returns `existing_prims` unchanged when the gradient has no linear rendering.
pub(crate) fn fill_prims(rect: Bx, gradient: &ChartGradient, existing_prims: Vec<Prim>) -> Vec<Prim> {
    let Some(mut bands) = bands(rect, gradient) else { return existing_prims };
    bands.extend(existing_prims);
    bands
}

/// Whether the gradient has a linear rendering at all (two or more usable stops and not a
/// radial/rect/shape path).
pub(crate) fn renderable(gradient: &ChartGradient) -> bool {
    linear(gradient).is_some()
}

/// Solid bands covering `rect`, perpendicular to the gradient angle, or `None` when the gradient
/// cannot be drawn as linear bands.
pub(crate) fn bands(rect: Bx, gradient: &ChartGradient) -> Option<Vec<Prim>> {
    if !(rect.w.is_finite() && rect.h.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let (angle, stops) = linear(gradient)?;
    let dir = direction(angle);
    let (lo, hi) = rect_projection(rect, dir);
    if hi - lo <= EPS {
        return None;
    }
    let step = (hi - lo) / BANDS as f32;
    let seam = if stops.iter().all(|stop| stop_rgba(stop)[3] == 255) { 0.5 } else { 0.0 };
    let mut out = Vec::with_capacity(BANDS);
    for i in 0..BANDS {
        let start = lo + step * i as f32;
        let end = if i + 1 == BANDS { hi } else { start + step };
        // Adjacent bands overlap by half a chart unit so independent antialiased coverage at the
        // shared boundary cannot sum to less than one and show a background seam.
        let t0 = if i == 0 { start } else { start - seam };
        let t1 = if i + 1 == BANDS { end } else { end + seam };
        let fill = color_at(&stops, ((start + end) * 0.5 - lo) / (hi - lo));
        if let Some(prim) = band_prim(rect, dir, t0, t1, fill) {
            out.push(prim);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Solid bands covering the area between the polylines `top` and `base` (`top[i]` pairs with
/// `base[i]`), clipped to that strip. `None` when the gradient cannot be banded.
pub(crate) fn area_bands(top: &[[f32; 2]], base: &[[f32; 2]], gradient: &ChartGradient) -> Option<Vec<Prim>> {
    let (angle, stops) = linear(gradient)?;
    let n = top.len().min(base.len());
    if n < 2 {
        return None;
    }
    let dir = direction(angle);
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for p in top.iter().take(n).chain(base.iter().take(n)) {
        let d = p[0] * dir[0] + p[1] * dir[1];
        lo = lo.min(d);
        hi = hi.max(d);
    }
    if hi - lo <= EPS {
        return None;
    }
    let height: Vec<f32> = top.iter().take(n).zip(base.iter().take(n)).map(|(t, b)| (t[1] - b[1]).abs()).collect();
    let centre: Vec<f32> = top.iter().take(n).zip(base.iter().take(n)).map(|(t, b)| (t[1] + b[1]) * 0.5).collect();
    let idx = sampled_indices(n, &height, &centre);
    let step = (hi - lo) / BANDS as f32;
    let seam = if stops.iter().all(|stop| stop_rgba(stop)[3] == 255) { 0.5 } else { 0.0 };
    let mut out = Vec::new();
    for i in 0..BANDS {
        let start = lo + step * i as f32;
        let end = if i + 1 == BANDS { hi } else { start + step };
        // Adjacent bands overlap by half a chart unit so independent antialiased coverage at the
        // shared boundary cannot sum to less than one and show a background seam.
        let t0 = if i == 0 { start } else { start - seam };
        let t1 = if i + 1 == BANDS { end } else { end + seam };
        let fill = color_at(&stops, ((start + end) * 0.5 - lo) / (hi - lo));
        for w in idx.windows(2) {
            let (ia, ib) = (w[0], w[1]);
            let quad = [top[ia], top[ib], base[ib], base[ia]];
            let mut poly = clip(&quad, dir, t0, true);
            poly = clip(&poly, dir, t1, false);
            if poly.len() >= 3 {
                out.push(Prim::Polygon { pts: poly, fill, stroke: None });
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Solid bands clipped to the annular sector of an inner radius `r_inner` and outer radius
/// `r_outer` around `(cx, cy)`, spanning `a0..a0 + sweep` (radians, 0 at 12 o'clock, clockwise).
/// Used by pie and doughnut slices, the only non-rectangular shapes this module bands.
pub(crate) fn wedge_bands(cx: f32, cy: f32, r_outer: f32, r_inner: f32, a0: f32, sweep: f32, gradient: &ChartGradient) -> Option<Vec<Prim>> {
    if !(cx.is_finite() && cy.is_finite() && r_outer.is_finite() && r_inner.is_finite()) || r_outer <= 0.0 || sweep.abs() <= EPS {
        return None;
    }
    let (angle, stops) = linear(gradient)?;
    let inner = r_inner.max(0.0).min(r_outer);
    let dir = direction(angle);
    // The sector outline is the subject: the outer arc, then the inner arc back (or the centre
    // for a full pie slice). The bands are convex slabs clipped against it.
    let steps = ((r_outer * sweep.abs() / 2.0).ceil() as usize).clamp(4, 256);
    let at = |r: f32, a: f32| [cx + r * a.sin(), cy - r * a.cos()];
    let mut poly: Vec<[f32; 2]> = (0..=steps).map(|k| at(r_outer, a0 + sweep * k as f32 / steps as f32)).collect();
    if inner > 0.0 {
        poly.extend((0..=steps).rev().map(|k| at(inner, a0 + sweep * k as f32 / steps as f32)));
    } else {
        poly.push([cx, cy]);
    }
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for p in &poly {
        let d = p[0] * dir[0] + p[1] * dir[1];
        lo = lo.min(d);
        hi = hi.max(d);
    }
    if hi - lo <= EPS {
        return None;
    }
    let step = (hi - lo) / BANDS as f32;
    let seam = if stops.iter().all(|stop| stop_rgba(stop)[3] == 255) { 0.5 } else { 0.0 };
    let mut out = Vec::new();
    for i in 0..BANDS {
        let start = lo + step * i as f32;
        let end = if i + 1 == BANDS { hi } else { start + step };
        // Adjacent bands overlap by half a chart unit so independent antialiased coverage at the
        // shared boundary cannot sum to less than one and show a background seam.
        let t0 = if i == 0 { start } else { start - seam };
        let t1 = if i + 1 == BANDS { end } else { end + seam };
        let fill = color_at(&stops, ((start + end) * 0.5 - lo) / (hi - lo));
        let band = clip(&clip(&poly, dir, t0, true), dir, t1, false);
        if band.len() >= 3 {
            out.push(Prim::Polygon { pts: band, fill, stroke: None });
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The gradient's colour halfway through, used where bands are too small to show (hairline bars
/// merged per pixel column).
pub(crate) fn mid_color(gradient: &ChartGradient) -> Rgba {
    match gradient.sanitized() {
        Some(g) => color_at(&g.stops, 0.5),
        None => gradient.stops.first().map_or([0, 0, 0, 255], stop_rgba),
    }
}

/// The sanitized stops and angle of a linear gradient; `None` for a radial/rect/shape path.
fn linear(gradient: &ChartGradient) -> Option<(f32, Vec<ChartGradientStop>)> {
    let g = gradient.sanitized()?;
    if matches!(g.path, Some(ChartGradientPath::Circle | ChartGradientPath::Rect | ChartGradientPath::Shape)) {
        return None;
    }
    Some((g.angle.unwrap_or(0.0), g.stops))
}

/// Unit direction a band position grows along (screen coordinates, y down).
fn direction(angle: f32) -> [f32; 2] {
    let r = angle.to_radians();
    [r.cos(), -r.sin()]
}

/// The projection interval of the rectangle's corners onto `dir`.
fn rect_projection(rect: Bx, dir: [f32; 2]) -> (f32, f32) {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for p in rect_points(rect) {
        let d = p[0] * dir[0] + p[1] * dir[1];
        lo = lo.min(d);
        hi = hi.max(d);
    }
    (lo, hi)
}

fn rect_points(rect: Bx) -> [[f32; 2]; 4] {
    [[rect.x, rect.y], [rect.x + rect.w, rect.y], [rect.x + rect.w, rect.y + rect.h], [rect.x, rect.y + rect.h]]
}

/// The primitive for one band: an axis-aligned rectangle for 0°/90°/180°/270°, else the rect
/// clipped by two parallel half-planes (a convex polygon).
fn band_prim(rect: Bx, dir: [f32; 2], t0: f32, t1: f32, fill: Rgba) -> Option<Prim> {
    if dir[0].abs() <= EPS {
        // Bands run horizontally; projection is y * dir[1].
        let scale = dir[1];
        if scale.abs() <= EPS {
            return None;
        }
        let (a, b) = (t0 / scale, t1 / scale);
        let (y0, y1) = (a.min(b).max(rect.y), a.max(b).min(rect.y + rect.h));
        return (y1 - y0 > EPS).then_some(Prim::Rect { x: rect.x, y: y0, w: rect.w, h: y1 - y0, fill: Some(fill), stroke: None, radius: 0.0 });
    }
    if dir[1].abs() <= EPS {
        // Bands run vertically; projection is x * dir[0].
        let scale = dir[0];
        let (a, b) = (t0 / scale, t1 / scale);
        let (x0, x1) = (a.min(b).max(rect.x), a.max(b).min(rect.x + rect.w));
        return (x1 - x0 > EPS).then_some(Prim::Rect { x: x0, y: rect.y, w: x1 - x0, h: rect.h, fill: Some(fill), stroke: None, radius: 0.0 });
    }
    let poly = clip(&rect_points(rect), dir, t0, true);
    let poly = clip(&poly, dir, t1, false);
    (poly.len() >= 3).then_some(Prim::Polygon { pts: poly, fill, stroke: None })
}

/// Sutherland–Hodgman clip of a convex polygon against `dot(p, dir) >= c` (`keep_ge`) or
/// `<= c`. Both the band slab and its subjects (rectangles/quads) are convex.
pub(super) fn clip(poly: &[[f32; 2]], dir: [f32; 2], c: f32, keep_ge: bool) -> Vec<[f32; 2]> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(poly.len() + 2);
    let mut prev = poly[poly.len() - 1];
    let mut prev_v = prev[0] * dir[0] + prev[1] * dir[1] - c;
    for &cur in poly {
        let cur_v = cur[0] * dir[0] + cur[1] * dir[1] - c;
        let cur_in = if keep_ge { cur_v >= -EPS } else { cur_v <= EPS };
        let prev_in = if keep_ge { prev_v >= -EPS } else { prev_v <= EPS };
        if cur_in != prev_in {
            let denom = cur_v - prev_v;
            let t = if denom.abs() < f32::EPSILON { 0.0 } else { (-prev_v / denom).clamp(0.0, 1.0) };
            out.push([prev[0] + (cur[0] - prev[0]) * t, prev[1] + (cur[1] - prev[1]) * t]);
        }
        if cur_in {
            out.push(cur);
        }
        prev = cur;
        prev_v = cur_v;
    }
    out
}

/// Indices sampled from `n` paired points, keeping the last point, at most `AREA_SEGMENTS` apart,
/// plus the strip's own local extrema: a peak that falls between two kept points would otherwise
/// be replaced by the straight edge joining its flat neighbours.
fn sampled_indices(n: usize, height: &[f32], centre: &[f32]) -> Vec<usize> {
    if n <= AREA_SEGMENTS {
        return (0..n).collect();
    }
    let step = (n - 1).div_ceil(AREA_SEGMENTS);
    let mut keep = vec![false; n];
    for i in (0..n).step_by(step) {
        keep[i] = true;
    }
    keep[n - 1] = true;
    let mut extrema = 0usize;
    for series in [height, centre] {
        if extrema >= AREA_SEGMENTS {
            break;
        }
        for i in 1..n - 1 {
            if keep[i] {
                continue;
            }
            let (a, b, c) = (series[i - 1], series[i], series[i + 1]);
            if (b - a) * (c - b) < 0.0 {
                keep[i] = true;
                extrema += 1;
                if extrema >= AREA_SEGMENTS {
                    break;
                }
            }
        }
    }
    (0..n).filter(|i| keep[*i]).collect()
}

/// The gradient's RGBA at `u` in 0..=1, interpolating stops linearly in premultiplied-free RGBA.
fn color_at(stops: &[ChartGradientStop], u: f32) -> Rgba {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else { return [0, 0, 0, 255] };
    let pos = u.clamp(0.0, 1.0) * 1000.0;
    if pos <= first.pos as f32 {
        return stop_rgba(first);
    }
    if pos >= last.pos as f32 {
        return stop_rgba(last);
    }
    for pair in stops.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if pos >= a.pos as f32 && pos <= b.pos as f32 {
            let span = (b.pos - a.pos) as f32;
            let f = if span <= 0.0 { 0.0 } else { (pos - a.pos as f32) / span };
            return lerp(stop_rgba(a), stop_rgba(b), f);
        }
    }
    stop_rgba(last)
}

/// A stop's colour with its percentage opacity folded into the alpha channel.
fn stop_rgba(stop: &ChartGradientStop) -> Rgba {
    let alpha = stop.alpha.map_or(stop.color[3], |pct| ((u16::from(stop.color[3]) * u16::from(pct.min(100))) / 100) as u8);
    [stop.color[0], stop.color[1], stop.color[2], alpha]
}

fn lerp(a: Rgba, b: Rgba, f: f32) -> Rgba {
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * f).round().clamp(0.0, 255.0) as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), mix(a[3], b[3])]
}

/// Most picture tiles one fill may produce.
const MAX_IMAGE_TILES: i64 = 256;
/// Most picture tiles one drawing may retain across all fills; once exhausted a fill falls back
/// whole rather than emitting partial tiles.
pub(crate) const MAX_DRAWING_IMAGE_TILES: usize = MAX_IMAGE_TILES as usize * 4;
/// Smallest tile edge in points, so tiny scales cannot ask for billions of tiles.
const MIN_TILE: f32 = 1.0;
/// Most points a picture's clip polygon may have. Area/line shapes can carry a point per data
/// sample; sampling the clipping outline bounds the vector each renderer copies.
const MAX_CLIP_POINTS: usize = 4096;

/// The tight box around a polygon, or `None` when it is empty, degenerate or non-finite.
pub(crate) fn polygon_rect(pts: &[[f32; 2]]) -> Option<Bx> {
    if pts.len() < 3 || !pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in pts {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    (x1 > x0 && y1 > y0).then_some(Bx { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// The polygon in the shape every renderer can bound: finite, without a repeated closing point,
/// and sampled evenly down to [`MAX_CLIP_POINTS`] when a data-driven outline is larger.
fn clip_polygon(pts: &[[f32; 2]]) -> Option<Vec<[f32; 2]>> {
    if pts.len() < 3 || !pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        return None;
    }
    let mut pts = pts.to_vec();
    if pts.first() == pts.last() {
        pts.pop();
    }
    if pts.len() > MAX_CLIP_POINTS {
        let last = pts.len() - 1;
        pts = (0..MAX_CLIP_POINTS).map(|k| pts[k * last / (MAX_CLIP_POINTS - 1)]).collect();
    }
    (pts.len() >= 3).then_some(pts)
}

/// Image primitives for `picture` inside `rect`, clipped to the polygon `clip` when given.
///
/// Without a tile this is one primitive stretching the (cropped) picture across `rect`. A tile
/// repeats the picture in a grid: the scale is the tile size as a percentage of the shape, the
/// offsets shift the grid, and the alignment token anchors it. Each emitted box is the tile's
/// visible part, its `source` reduced to the same part of the picture. `None` when the picture cannot be rendered at all (so the caller keeps the
/// solid fill); an empty vector when it is valid but paints nothing, such as a zero tile scale.
pub(crate) fn picture_prims(
    rect: Bx,
    picture: &gridcraft_model::ChartPictureFill,
    clip: Option<&[[f32; 2]]>,
    tiles_left: &mut usize,
) -> Option<Vec<Prim>> {
    let picture = picture.clone().sanitized()?;
    if ![rect.x, rect.y, rect.w, rect.h].iter().all(|v| v.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0 {
        return Some(Vec::new());
    }
    let alpha = picture.alpha.map_or(1.0, |a| f32::from(a) / 100.0).clamp(0.0, 1.0);
    // A fully transparent picture paints nothing: do not charge tiles or clip it.
    if alpha <= 0.0 {
        return Some(Vec::new());
    }
    let full = [0.0, 0.0, 1.0, 1.0];
    let crop = picture.source_rect.map_or(full, |r| [r[0] / 100.0, r[1] / 100.0, r[2] / 100.0, r[3] / 100.0]);
    if crop[2] - crop[0] <= EPS || crop[3] - crop[1] <= EPS {
        return Some(Vec::new());
    }
    // One clip identity shared by every tile: the print mask cache keys on the clip `Arc`'s
    // address, so per-tile clones of the same polygon must not allocate fresh `Arc`s.
    let clip: Option<std::sync::Arc<Vec<[f32; 2]>>> = clip.and_then(clip_polygon).map(std::sync::Arc::new);
    let image = |x: f32, y: f32, w: f32, h: f32, source: Option<[f32; 4]>, clip: Option<std::sync::Arc<Vec<[f32; 2]>>>| Prim::Image {
        x,
        y,
        w,
        h,
        data: picture.data.clone(),
        mime: picture.mime.clone(),
        alpha,
        source,
        clip: clip.clone(),
        fallback: None,
        fallback_clip: None,
        decorative: false,
    };
    let Some(tile) = picture.tile.as_ref() else {
        if *tiles_left == 0 {
            return None;
        }
        *tiles_left -= 1;
        return Some(vec![image(rect.x, rect.y, rect.w, rect.h, (crop != full).then_some(crop), clip)]);
    };
    let scale = |v: Option<f32>| v.map_or(1.0, |pct| (pct / 100.0).clamp(0.0, 1.0));
    let (sx, sy) = (scale(tile.scale_x), scale(tile.scale_y));
    if sx <= 0.0 || sy <= 0.0 {
        return Some(Vec::new());
    }
    let (tw, th) = ((rect.w * sx).max(MIN_TILE), (rect.h * sy).max(MIN_TILE));
    let (ax, ay) = tile_align(tile.align.as_deref());
    let ox = rect.x + ax * (rect.w - tw) + tile.offset_x.unwrap_or(0.0);
    let oy = rect.y + ay * (rect.h - th) + tile.offset_y.unwrap_or(0.0);
    // Tile indices whose box intersects the shape, before any allowance check. Float-to-int
    // casts saturate; count with wide arithmetic so an offset grid cannot overflow into a
    // bounded one. A grid past either allowance falls back whole instead of painting a partial
    // grid that leaves part of the shape unpainted.
    let k0 = ((rect.x - ox) / tw).floor() as i64;
    let k1 = ((rect.right() - ox) / tw).ceil() as i64;
    let l0 = ((rect.y - oy) / th).floor() as i64;
    let l1 = ((rect.bottom() - oy) / th).ceil() as i64;
    let cols = (i128::from(k1) - i128::from(k0)).max(0) as u128;
    let rows = (i128::from(l1) - i128::from(l0)).max(0) as u128;
    let Some(tiles) = cols.checked_mul(rows) else { return None };
    if tiles == 0 {
        return Some(Vec::new());
    }
    if tiles > MAX_IMAGE_TILES as u128 || tiles > *tiles_left as u128 {
        return None;
    }
    *tiles_left -= tiles as usize;
    let flip = tile.mirror.as_deref().unwrap_or("none");
    let (flip_x, flip_y) = (flip.contains('x'), flip.contains('y'));
    let mut out = Vec::new();
    for j in l0..l1 {
        let ty = oy + j as f32 * th;
        let y0 = ty.max(rect.y);
        let y1 = (ty + th).min(rect.bottom());
        if y1 <= y0 {
            continue;
        }
        let v0 = ((y0 - ty) / th).clamp(0.0, 1.0);
        let v1 = ((y1 - ty) / th).clamp(0.0, 1.0);
        for k in k0..k1 {
            let tx = ox + k as f32 * tw;
            let x0 = tx.max(rect.x);
            let x1 = (tx + tw).min(rect.right());
            if x1 <= x0 {
                continue;
            }
            let u0 = ((x0 - tx) / tw).clamp(0.0, 1.0);
            let u1 = ((x1 - tx) / tw).clamp(0.0, 1.0);
            let (u0, u1) = if flip_x { (1.0 - u1, 1.0 - u0) } else { (u0, u1) };
            let (v0, v1) = if flip_y { (1.0 - v1, 1.0 - v0) } else { (v0, v1) };
            let source = [
                crop[0] + (crop[2] - crop[0]) * u0,
                crop[1] + (crop[3] - crop[1]) * v0,
                crop[0] + (crop[2] - crop[0]) * u1,
                crop[1] + (crop[3] - crop[1]) * v1,
            ];
            let cropped = source != full;
            out.push(image(x0, y0, x1 - x0, y1 - y0, cropped.then_some(source), clip.clone()));
        }
    }
    Some(out)
}

/// The tile grid's anchor inside the shape for a DrawingML `a:tile@algn` token.
fn tile_align(align: Option<&str>) -> (f32, f32) {
    match align.unwrap_or("tl") {
        "ctr" => (0.5, 0.5),
        "tr" => (1.0, 0.0),
        "br" => (1.0, 1.0),
        "bl" => (0.0, 1.0),
        "t" => (0.5, 0.0),
        "b" => (0.5, 1.0),
        "l" => (0.0, 0.5),
        "r" => (1.0, 0.5),
        _ => (0.0, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_model::ChartGradientStop;

    fn rect() -> Bx {
        Bx { x: 0.0, y: 0.0, w: 100.0, h: 50.0 }
    }

    fn fills(prims: &[Prim]) -> Vec<Rgba> {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Rect { fill: Some(f), .. } => Some(*f),
                Prim::Polygon { fill, .. } => Some(*fill),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn two_stop_vertical_gradient_has_interpolated_bands() {
        let mut g = ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
        g.angle = Some(90.0);
        let prims = fill_prims(rect(), &g, Vec::new());
        assert!(prims.len() >= 24, "{} bands", prims.len());
        let colors = fills(&prims);
        assert_eq!(colors.len(), prims.len(), "every band is a solid primitive");
        for w in colors.windows(2) {
            assert!(w[0][0] >= w[1][0] && w[0][2] <= w[1][2], "red falls and blue rises: {:?} -> {:?}", w[0], w[1]);
        }
        let distinct: std::collections::BTreeSet<[u8; 4]> = colors.iter().copied().collect();
        assert!(distinct.len() > 10, "{} distinct colours", distinct.len());
        // 90° grows bottom-to-top: the first band sits at the bottom.
        for p in &prims {
            if let Prim::Rect { y: _, h, w, .. } = p {
                assert_eq!(*w, 100.0);
                let step = 50.0 / BANDS as f32;
                assert!(*h >= step - 0.01 && *h <= step + 1.01, "interior bands overlap by up to 1 unit, not more");
            }
        }
        assert!(matches!(prims.first(), Some(Prim::Rect { y, .. }) if *y > 45.0));
    }

    #[test]
    fn angle_changes_orientation() {
        let mut g = ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
        g.angle = Some(0.0);
        let horizontal = fill_prims(rect(), &g, Vec::new());
        g.angle = Some(90.0);
        let vertical = fill_prims(rect(), &g, Vec::new());
        for p in &horizontal {
            assert!(matches!(p, Prim::Rect { h, .. } if (*h - 50.0).abs() < 0.01), "{p:?}");
        }
        for p in &vertical {
            assert!(matches!(p, Prim::Rect { w, .. } if (*w - 100.0).abs() < 0.01), "{p:?}");
        }
        // A diagonal has no axis-aligned bands, so it clips the rectangle into polygons.
        g.angle = Some(45.0);
        let diagonal = fill_prims(rect(), &g, Vec::new());
        assert!(diagonal.iter().all(|p| matches!(p, Prim::Polygon { .. })), "{diagonal:?}");
    }

    #[test]
    fn stop_alpha_is_respected() {
        let mut g = ChartGradient::two_stop([10, 20, 30, 255], [40, 50, 60, 255]);
        g.stops[0].alpha = Some(50);
        g.stops[1].alpha = Some(50);
        let prims = fill_prims(rect(), &g, Vec::new());
        for color in fills(&prims) {
            assert_eq!(color[3], 127, "{color:?}");
        }
    }

    #[test]
    fn unrenderable_gradients_keep_the_existing_prims() {
        let existing = Prim::Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0, fill: Some([1, 2, 3, 255]), stroke: None, radius: 0.0 };
        let one_stop = ChartGradient { stops: vec![ChartGradientStop { pos: 0, color: [1, 2, 3, 255], alpha: None }], ..Default::default() };
        assert!(bands(rect(), &one_stop).is_none());
        assert_eq!(fill_prims(rect(), &one_stop, vec![existing.clone()]), vec![existing.clone()]);

        let mut radial = ChartGradient::two_stop([1, 2, 3, 255], [4, 5, 6, 255]);
        radial.path = Some(ChartGradientPath::Circle);
        assert!(bands(rect(), &radial).is_none());
        assert_eq!(fill_prims(rect(), &radial, vec![existing.clone()]), vec![existing]);
    }

    #[test]
    fn tile_offsets_are_distances_in_points() {
        // A 50-point tile (50% of the 100-point box) shifted by 10 points: the point offset
        // places the unclipped tile's origin at 10, not at 10% of the tile (5).
        let picture = gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![1, 2, 3]),
            mime: "image/png".into(),
            tile: Some(gridcraft_model::ChartTile {
                offset_x: Some(10.0),
                offset_y: Some(10.0),
                scale_x: Some(50.0),
                scale_y: Some(50.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut tiles_left = MAX_DRAWING_IMAGE_TILES;
        let prims = picture_prims(Bx { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, &picture, None, &mut tiles_left).expect("tiled prims");
        let boxes: Vec<(f32, f32, f32, f32)> = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Image { x, y, w, h, .. } => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .collect();
        assert!(
            boxes
                .iter()
                .any(|(x, y, w, h)| (*x - 10.0).abs() < 0.01 && (*y - 10.0).abs() < 0.01 && (*w - 50.0).abs() < 0.01 && (*h - 50.0).abs() < 0.01),
            "the tile grid starts 10 points in: {boxes:?}"
        );
        // The strip before the shifted grid holds the wrapped part of the picture.
        let wrapped = prims
            .iter()
            .find_map(|p| match p {
                Prim::Image { x, y, source: Some(source), .. } if *x < 0.01 && *y < 0.01 => Some(*source),
                _ => None,
            })
            .expect("the wrapped corner tile");
        assert!(wrapped[0] > 0.79 && wrapped[1] > 0.79, "the wrapped tile shows the far edge of the picture: {wrapped:?}");
    }

    #[test]
    fn an_offset_tiled_grid_is_admitted_as_a_whole_or_not_at_all() {
        // The complete grid needs 200 one-point tiles at x = -299..-99; clamping the absolute
        // indices to the allowance would accept only 157 tiles and leave x = 0..43 unpainted.
        let picture = |scale_x: f32| gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![1, 2, 3]),
            mime: "image/png".into(),
            tile: Some(gridcraft_model::ChartTile {
                scale_x: Some(scale_x),
                scale_y: Some(100.0),
                align: Some("tr".into()),
                offset_x: Some(100.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut tiles_left = MAX_DRAWING_IMAGE_TILES;
        let prims = picture_prims(Bx { x: 0.0, y: 0.0, w: 200.0, h: 10.0 }, &picture(0.5), None, &mut tiles_left).expect("complete grid");
        assert_eq!(prims.len(), 200, "all 200 tiles of the complete grid are emitted");
        let left = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Image { x, .. } => Some(*x),
                _ => None,
            })
            .fold(f32::INFINITY, f32::min);
        assert!(left.abs() < 0.01, "the grid covers the destination from its left edge: {left}");
        assert_eq!(tiles_left, MAX_DRAWING_IMAGE_TILES - 200);

        // Past the allowance (400 one-point tiles), the whole fill falls back instead of a crop.
        let mut tiles_left = MAX_DRAWING_IMAGE_TILES;
        let prims = picture_prims(Bx { x: 0.0, y: 0.0, w: 400.0, h: 10.0 }, &picture(0.2), None, &mut tiles_left);
        assert!(prims.is_none(), "a grid past the tile allowance falls back whole");
        assert_eq!(tiles_left, MAX_DRAWING_IMAGE_TILES, "no partial grid was charged");
    }

    #[test]
    fn a_transparent_picture_does_not_charge_the_tile_allowance() {
        let picture = gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![1, 2, 3, 4]),
            mime: "image/png".into(),
            alpha: Some(0),
            tile: Some(gridcraft_model::ChartTile { scale_x: Some(10.0), scale_y: Some(10.0), ..Default::default() }),
            ..Default::default()
        };
        let mut tiles_left = 1usize;
        let prims =
            picture_prims(Bx { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, &picture, None, &mut tiles_left).expect("a transparent picture is valid");
        assert!(prims.is_empty(), "a fully transparent picture paints nothing");
        assert_eq!(tiles_left, 1, "a transparent picture charges no tiles");
    }

    #[test]
    fn tiled_picture_tiles_share_one_clip_identity() {
        let picture = gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![1, 2, 3]),
            mime: "image/png".into(),
            tile: Some(gridcraft_model::ChartTile { scale_x: Some(25.0), scale_y: Some(25.0), ..Default::default() }),
            ..Default::default()
        };
        let clip = vec![[0.0, 0.0], [100.0, 0.0], [0.0, 100.0]];
        let mut tiles_left = MAX_DRAWING_IMAGE_TILES;
        let prims = picture_prims(Bx { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, &picture, Some(&clip), &mut tiles_left).expect("tiled prims");
        let clips: Vec<&std::sync::Arc<Vec<[f32; 2]>>> = prims
            .iter()
            .filter_map(|prim| match prim {
                Prim::Image { clip: Some(clip), .. } => Some(clip),
                _ => None,
            })
            .collect();
        assert!(clips.len() > 1, "several tiles are emitted: {prims:?}");
        assert!(clips.iter().all(|shared| std::sync::Arc::ptr_eq(shared, clips[0])), "every tile shares one clip identity");
    }

    #[test]
    fn finalized_tiled_picture_tiles_keep_one_clip_identity() {
        // PDF output consumes the finalized primitives: finalizing must not allocate a fresh
        // clip per tile, or the print mask cache scans the same polygon for every tile again.
        let picture = gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![1, 2, 3]),
            mime: "image/png".into(),
            tile: Some(gridcraft_model::ChartTile { scale_x: Some(25.0), scale_y: Some(25.0), ..Default::default() }),
            ..Default::default()
        };
        let clip = vec![[0.0, 0.0], [100.0, 0.0], [0.0, 100.0]];
        let mut tiles_left = MAX_DRAWING_IMAGE_TILES;
        let prims = picture_prims(Bx { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, &picture, Some(&clip), &mut tiles_left).expect("tiled prims");
        let finalized = super::super::finalize(prims, 100.0, 100.0);
        let clips: Vec<&std::sync::Arc<Vec<[f32; 2]>>> = finalized
            .iter()
            .filter_map(|prim| match prim {
                Prim::Image { clip: Some(clip), .. } => Some(clip),
                _ => None,
            })
            .collect();
        assert!(clips.len() > 1, "several finalized tiles carry a clip: {finalized:?}");
        assert!(clips.iter().all(|shared| std::sync::Arc::ptr_eq(shared, clips[0])), "every finalized tile shares one clip identity");
        assert_eq!(clips[0].as_slice(), clip.as_slice(), "the shared clip is still the tile's polygon");
    }

    #[test]
    fn area_bands_are_clipped_to_the_strip() {
        let g = ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
        let top = vec![[0.0, 10.0], [50.0, 20.0], [100.0, 10.0]];
        let base = vec![[0.0, 50.0], [50.0, 50.0], [100.0, 50.0]];
        let prims = area_bands(&top, &base, &g).expect("bands");
        assert!(prims.len() > 24, "{} fragments", prims.len());
        for p in &prims {
            let Prim::Polygon { pts, .. } = p else { panic!("{p:?}") };
            for q in pts {
                assert!((-0.01..=100.01).contains(&q[0]) && (9.99..=50.01).contains(&q[1]), "{q:?}");
            }
        }
    }
}
