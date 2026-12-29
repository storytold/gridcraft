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
    let mut out = Vec::with_capacity(BANDS);
    for i in 0..BANDS {
        let t0 = lo + step * i as f32;
        let t1 = if i + 1 == BANDS { hi } else { t0 + step };
        let fill = color_at(&stops, ((t0 + t1) * 0.5 - lo) / (hi - lo));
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
    let mut out = Vec::new();
    for i in 0..BANDS {
        let t0 = lo + step * i as f32;
        let t1 = if i + 1 == BANDS { hi } else { t0 + step };
        let fill = color_at(&stops, ((t0 + t1) * 0.5 - lo) / (hi - lo));
        for w in idx.windows(2) {
            let (ia, ib) = (w[0], w[1]);
            let (ta, tb, ba, bb) = (top[ia], top[ib], base[ia], base[ib]);
            // A strip whose top crosses its base is a bowtie: clipping that quad can give a
            // non-convex polygon. Split it at the crossing into two triangles first (each convex),
            // so every clipped band stays convex for the screen mesh.
            let mut push = |piece: &[[f32; 2]]| {
                let mut poly = clip(piece, dir, t0, true);
                poly = clip(&poly, dir, t1, false);
                if poly.len() >= 3 {
                    out.push(Prim::Polygon { pts: poly, fill, stroke: None });
                }
            };
            if let Some(x) = strip_cross(ta, tb, ba, bb) {
                push(&[ta, x, ba]);
                push(&[tb, x, bb]);
            } else {
                // Keep a non-crossing strip as one convex quad: splitting it into two triangles
                // would double-cover the shared diagonal for a translucent fill.
                push(&[ta, tb, bb, ba]);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Where the top segment `a`–`b` properly crosses the base segment `c`–`d`.
fn strip_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> Option<[f32; 2]> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() <= EPS {
        return None;
    }
    let q = [c[0] - a[0], c[1] - a[1]];
    let t = (q[0] * s[1] - q[1] * s[0]) / den;
    let u = (q[0] * r[1] - q[1] * r[0]) / den;
    (t > EPS && t < 1.0 - EPS && u > EPS && u < 1.0 - EPS).then(|| [a[0] + t * r[0], a[1] + t * r[1]])
}

/// Arc segments a wedge sector is split into for banding: roughly one per 2 points of outer arc,
/// bounded so a tiny or huge slice stays cheap.
fn wedge_steps(r_outer: f32, sweep: f32) -> usize {
    ((r_outer * sweep.abs() / 2.0).ceil() as usize).clamp(4, 256)
}

/// Solid bands clipped to the annular sector of an inner radius `r_inner` and outer radius
/// `r_outer` around `(cx, cy)`, spanning `a0..a0 + sweep` (radians, 0 at 12 o'clock, clockwise).
/// Used by pie and doughnut slices, the only non-rectangular shapes this module bands.
///
/// The sector is split into radial quads (triangles for a full pie slice): each piece is convex,
/// so clipping it to a band slab stays convex and the screen painter's convex polygon fast path
/// applies. One polygon for the whole clipped band would be concave with arc vertices that are
/// not the paired top/baseline points the screen's area mesh assumes.
pub(crate) fn wedge_bands(cx: f32, cy: f32, r_outer: f32, r_inner: f32, a0: f32, sweep: f32, gradient: &ChartGradient) -> Option<Vec<Prim>> {
    if !(cx.is_finite() && cy.is_finite() && r_outer.is_finite() && r_inner.is_finite()) || r_outer <= 0.0 || sweep.abs() <= EPS {
        return None;
    }
    let (angle, stops) = linear(gradient)?;
    let inner = r_inner.max(0.0).min(r_outer);
    let dir = direction(angle);
    let steps = wedge_steps(r_outer, sweep);
    let at = |r: f32, a: f32| [cx + r * a.sin(), cy - r * a.cos()];
    let angle_at = |k: usize| a0 + sweep * k as f32 / steps as f32;
    let mut pieces: Vec<(Vec<[f32; 2]>, f32, f32)> = Vec::with_capacity(steps);
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for k in 0..steps {
        let (a_0, a_1) = (angle_at(k), angle_at(k + 1));
        let piece = if inner > 0.0 {
            vec![at(r_outer, a_0), at(r_outer, a_1), at(inner, a_1), at(inner, a_0)]
        } else {
            vec![at(r_outer, a_0), at(r_outer, a_1), [cx, cy]]
        };
        let (mut p_lo, mut p_hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &piece {
            let d = p[0] * dir[0] + p[1] * dir[1];
            p_lo = p_lo.min(d);
            p_hi = p_hi.max(d);
        }
        lo = lo.min(p_lo);
        hi = hi.max(p_hi);
        pieces.push((piece, p_lo, p_hi));
    }
    if hi - lo <= EPS {
        return None;
    }
    let step = (hi - lo) / BANDS as f32;
    let mut out = Vec::new();
    for i in 0..BANDS {
        let t0 = lo + step * i as f32;
        let t1 = if i + 1 == BANDS { hi } else { t0 + step };
        let fill = color_at(&stops, ((t0 + t1) * 0.5 - lo) / (hi - lo));
        for (piece, p_lo, p_hi) in &pieces {
            // A piece outside the slab contributes nothing.
            if *p_hi < t0 - EPS || *p_lo > t1 + EPS {
                continue;
            }
            let band = clip(&clip(piece, dir, t0, true), dir, t1, false);
            if band.len() >= 3 {
                out.push(Prim::Polygon { pts: band, fill, stroke: None });
            }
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

/// Most picture tiles one fill may produce; past this the remaining shape is left unpainted,
/// keeping a hostile `a:tile` from flooding the primitive list.
const MAX_IMAGE_TILES: i64 = 256;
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
        // Keep each bucket's endpoints and vertical extrema: an isolated peak must survive the
        // reduction, or the picture mask would cut it off from the area it fills.
        let mut bucket = 2;
        loop {
            let mut sampled = Vec::with_capacity(MAX_CLIP_POINTS);
            for chunk in pts.chunks(bucket) {
                let base = sampled.len();
                let low = chunk.iter().enumerate().min_by(|a, b| a.1[1].total_cmp(&b.1[1])).map_or(0, |(i, _)| i);
                let high = chunk.iter().enumerate().max_by(|a, b| a.1[1].total_cmp(&b.1[1])).map_or(chunk.len() - 1, |(i, _)| i);
                let mut picks = [0, chunk.len() - 1, low, high];
                picks.sort_unstable();
                let mut previous = None;
                for i in picks {
                    if previous == Some(i) || i >= chunk.len() {
                        continue;
                    }
                    previous = Some(i);
                    let point = chunk[i];
                    if sampled.len() == base || sampled.last() != Some(&point) {
                        sampled.push(point);
                    }
                }
                if sampled.len() > MAX_CLIP_POINTS {
                    break;
                }
            }
            if sampled.len() <= MAX_CLIP_POINTS {
                pts = sampled;
                break;
            }
            bucket += 1;
            if bucket >= pts.len() {
                let last = pts.len() - 1;
                pts = (0..MAX_CLIP_POINTS).map(|k| pts[k * last / (MAX_CLIP_POINTS - 1)]).collect();
                break;
            }
        }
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
pub(crate) fn picture_prims(rect: Bx, picture: &gridcraft_model::ChartPictureFill, clip: Option<&[[f32; 2]]>) -> Option<Vec<Prim>> {
    let picture = picture.clone().sanitized()?;
    if ![rect.x, rect.y, rect.w, rect.h].iter().all(|v| v.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0 {
        return Some(Vec::new());
    }
    let alpha = picture.alpha.map_or(1.0, |a| f32::from(a) / 100.0).clamp(0.0, 1.0);
    let full = [0.0, 0.0, 1.0, 1.0];
    // `source_rect` holds the crop insets `[left, top, right, bottom]` in percent — the crop pane's
    // fields and DrawingML's `a:srcRect` alike. The part of the picture that survives is the
    // rectangle they leave, so the endpoints are `[left/100, top/100, 1-right/100, 1-bottom/100]`.
    let crop = picture.source_rect.map_or(full, |r| [r[0] / 100.0, r[1] / 100.0, 1.0 - r[2] / 100.0, 1.0 - r[3] / 100.0]);
    if crop[2] - crop[0] <= EPS || crop[3] - crop[1] <= EPS {
        return Some(Vec::new());
    }
    let clip = clip.and_then(clip_polygon);
    let image = |x: f32, y: f32, w: f32, h: f32, source: Option<[f32; 4]>, clip: Option<Vec<[f32; 2]>>| Prim::Image {
        x,
        y,
        w,
        h,
        data: picture.data.clone(),
        mime: picture.mime.clone(),
        alpha,
        source,
        clip,
    };
    let Some(tile) = picture.tile.as_ref() else {
        return Some(vec![image(rect.x, rect.y, rect.w, rect.h, (crop != full).then_some(crop), clip)]);
    };
    let scale = |v: Option<f32>| v.map_or(1.0, |pct| if pct.is_finite() { (pct / 100.0).max(0.0) } else { 1.0 });
    let (sx, sy) = (scale(tile.scale_x), scale(tile.scale_y));
    if sx <= 0.0 || sy <= 0.0 {
        return Some(Vec::new());
    }
    let (mut tw, mut th) = ((rect.w * sx).max(MIN_TILE), (rect.h * sy).max(MIN_TILE));
    let (ax, ay) = tile_align(tile.align.as_deref());
    // A 1% tile needs thousands of cells on a normal chart. Rather than stopping the grid at the
    // budget and leaving the rest of the shape blank, redraw on a progressively coarser lattice
    // (each cell still shows the picture) until the whole shape fits the primitive budget.
    let mut k0 = 0;
    let mut k1 = 0;
    let mut l0 = 0;
    let mut l1 = 0;
    let mut ox = 0.0;
    let mut oy = 0.0;
    for step in 0..64 {
        ox = rect.x + ax * (rect.w - tw) + tile.offset_x.unwrap_or(0.0) / 100.0 * tw;
        oy = rect.y + ay * (rect.h - th) + tile.offset_y.unwrap_or(0.0) / 100.0 * th;
        // The count has to use the whole intersecting grid: capping the index first reads a
        // 1,000-column grid as 256, so the loop below decides it fits and the rest of the shape is
        // left blank. Float-to-int casts saturate and the products are saturating, so a hostile
        // tile scale cannot overflow the count.
        let rk0 = ((rect.x - ox) / tw).floor() as i64;
        let rk1 = ((rect.right() - ox) / tw).ceil() as i64;
        let rl0 = ((rect.y - oy) / th).floor() as i64;
        let rl1 = ((rect.bottom() - oy) / th).ceil() as i64;
        let cells = rk1.saturating_sub(rk0).max(0).saturating_mul(rl1.saturating_sub(rl0).max(0));
        // A grid that fits keeps its complete index range: clamping absolute indices at 256 would
        // drop the last tile of an exactly 256-tile grid. Only an unfittable grid is capped.
        if cells <= MAX_IMAGE_TILES {
            (k0, k1, l0, l1) = (rk0, rk1, rl0, rl1);
        } else {
            k0 = rk0.max(-MAX_IMAGE_TILES);
            k1 = rk1.min(MAX_IMAGE_TILES);
            l0 = rl0.max(-MAX_IMAGE_TILES);
            l1 = rl1.min(MAX_IMAGE_TILES);
        }
        // The last step assigns the bounds the emitter uses, so it must not grow `tw` past them.
        if cells <= MAX_IMAGE_TILES || step == 63 {
            break;
        }
        let factor = ((cells as f32 / MAX_IMAGE_TILES as f32).sqrt()).max(1.01);
        tw *= factor;
        th *= factor;
    }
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
            if out.len() >= MAX_IMAGE_TILES as usize {
                return Some(out);
            }
            let tx = ox + k as f32 * tw;
            let x0 = tx.max(rect.x);
            let x1 = (tx + tw).min(rect.right());
            if x1 <= x0 {
                continue;
            }
            let u0 = ((x0 - tx) / tw).clamp(0.0, 1.0);
            let u1 = ((x1 - tx) / tw).clamp(0.0, 1.0);
            // `a:tile@flip` mirrors alternate tiles. Mirror the full tile's coordinates before
            // clipping: a clipped tile samples the mirrored part of the crop (the reversed
            // endpoints tell the sampler to run right-to-left), not the crop mirrored on itself.
            let mirror = tile.mirror.as_deref().unwrap_or("");
            let (u0, u1) = if mirror.contains('x') && k.rem_euclid(2) == 1 { (1.0 - u0, 1.0 - u1) } else { (u0, u1) };
            let (v0, v1) = if mirror.contains('y') && j.rem_euclid(2) == 1 { (1.0 - v0, 1.0 - v1) } else { (v0, v1) };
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
                assert!((*h - 50.0 / BANDS as f32).abs() < 0.01);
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
    fn a_non_crossing_area_strip_is_one_quad_per_band() {
        // Splitting each strip into two triangles double-covers the diagonal for translucent
        // fills; a non-crossing segment must stay one quad.
        let g = ChartGradient::two_stop([255, 0, 0, 128], [255, 0, 0, 128]);
        let top = vec![[0.0, 0.0], [28.0, 0.0]];
        let base = vec![[0.0, 28.0], [28.0, 28.0]];
        let prims = area_bands(&top, &base, &g).expect("bands");
        assert_eq!(prims.len(), BANDS, "one polygon per band, not two triangles: {prims:?}");
        assert!(prims.iter().all(|p| matches!(p, Prim::Polygon { .. })), "{prims:?}");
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

#[cfg(test)]
mod tiling_tests {
    use super::*;

    fn picture(scale: f32) -> gridcraft_model::ChartPictureFill {
        gridcraft_model::ChartPictureFill {
            data: std::sync::Arc::new(vec![0x89, b'P', b'N', b'G']),
            mime: "image/png".into(),
            tile: Some(gridcraft_model::ChartTile { scale_x: Some(scale), scale_y: Some(scale), ..Default::default() }),
            ..Default::default()
        }
    }

    /// A 1% tile needs thousands of cells; the grid coarsens so the shape is still covered.
    #[test]
    fn a_dense_tile_grid_still_covers_the_whole_shape() {
        let rect = Bx { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let prims = picture_prims(rect, &picture(1.0), None).expect("the picture tiles");
        assert!(prims.len() <= MAX_IMAGE_TILES as usize, "{} tiles exceed the budget", prims.len());
        assert!(!prims.is_empty());
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for p in &prims {
            let Prim::Image { x, y, w, h, .. } = p else { panic!("{p:?}") };
            min_x = min_x.min(*x);
            max_x = max_x.max(x + w);
            min_y = min_y.min(*y);
            max_y = max_y.max(y + h);
        }
        assert!((min_x - rect.x).abs() < 0.01, "left edge covered: {min_x}");
        assert!((max_x - rect.right()).abs() < 0.01, "right edge covered: {max_x}");
        assert!((min_y - rect.y).abs() < 0.01, "top edge covered: {min_y}");
        assert!((max_y - rect.bottom()).abs() < 0.01, "bottom edge covered: {max_y}");
    }

    #[test]
    fn tile_scales_above_100_percent_stretch_each_axis() {
        let rect = Bx { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let source = |sx: f32, sy: f32| {
            let fill = gridcraft_model::ChartPictureFill {
                tile: Some(gridcraft_model::ChartTile { scale_x: Some(sx), scale_y: Some(sy), ..Default::default() }),
                ..picture(100.0)
            };
            match picture_prims(rect, &fill, None).expect("the picture tiles").first() {
                Some(Prim::Image { source, .. }) => *source,
                other => panic!("expected an image tile, got {other:?}"),
            }
        };
        assert_eq!(source(200.0, 100.0), Some([0.0, 0.0, 0.5, 1.0]));
        assert_eq!(source(100.0, 200.0), Some([0.0, 0.0, 1.0, 0.5]));
        assert_eq!(source(200.0, 200.0), Some([0.0, 0.0, 0.5, 0.5]));
    }

    /// The grid count must run before the index range is capped: clamped first, a grid wider than
    /// the cap reads as exactly `MAX_IMAGE_TILES` cells, the loop calls it a fit, and the rest of
    /// the shape is never painted.
    #[test]
    fn a_tile_grid_wider_than_the_index_cap_still_covers_the_whole_shape() {
        let rect = Bx { x: 0.0, y: 0.0, w: 1000.0, h: 50.0 };
        let fill = gridcraft_model::ChartPictureFill {
            tile: Some(gridcraft_model::ChartTile { scale_x: Some(0.1), scale_y: Some(100.0), ..Default::default() }),
            ..picture(1.0)
        };
        let prims = picture_prims(rect, &fill, None).expect("the picture tiles");
        assert!(prims.len() <= MAX_IMAGE_TILES as usize, "{} tiles exceed the budget", prims.len());
        assert!(!prims.is_empty());
        let mut max_x = f32::MIN;
        for p in &prims {
            let Prim::Image { x, w, .. } = p else { panic!("{p:?}") };
            max_x = max_x.max(x + w);
        }
        assert!((max_x - rect.right()).abs() < 0.01, "the right edge is covered: {max_x}");
    }
}
