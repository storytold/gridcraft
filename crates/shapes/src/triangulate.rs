//! Ear-clipping triangulation for closed preset outlines.
//!
//! Painters that can only fill convex polygons (the egui sheet painter) use this to fill concave
//! preset outlines — star notches, callout scallops, arrow necks — without the fan triangulation
//! that would bridge across them. [`triangles`] returns the corners; [`triangle_indices`] returns
//! indices into the caller's own vertex list, so a painter can build one mesh with shared
//! vertices (no anti-aliasing seams between adjacent triangles).

/// Ear-clipping triangles for a simple polygon, in either winding.
///
/// Degenerate and duplicate vertices are dropped. When the outline is self-intersecting,
/// degenerate, or otherwise not ear-clippable, a fan from the first vertex is returned so that the
/// painter still fills something.
pub fn triangles(points: &[[f32; 2]]) -> Vec<[[f32; 2]; 3]> {
    // A dense soft-edge fallback outline can have thousands of vertices; ear clipping is O(n^2)
    // per ear, so decimate before triangulating and map the corners back to the original points.
    let stride = (points.len() / 512).max(1);
    if stride > 1 {
        let mut indices: Vec<usize> = (0..points.len()).step_by(stride).collect();
        let extremes = [
            (0..points.len()).min_by(|a, b| points[*a][0].total_cmp(&points[*b][0])),
            (0..points.len()).max_by(|a, b| points[*a][0].total_cmp(&points[*b][0])),
            (0..points.len()).min_by(|a, b| points[*a][1].total_cmp(&points[*b][1])),
            (0..points.len()).max_by(|a, b| points[*a][1].total_cmp(&points[*b][1])),
        ];
        indices.extend(extremes.into_iter().flatten());
        indices.sort_unstable();
        indices.dedup();
        let sampled: Vec<[f32; 2]> = indices.iter().map(|&i| points[i]).collect();
        return triangle_indices(&sampled)
            .into_iter()
            .map(|[a, b, c]| [points[indices[a as usize]], points[indices[b as usize]], points[indices[c as usize]]])
            .collect();
    }
    triangle_indices(points).into_iter().map(|[a, b, c]| [points[a as usize], points[b as usize], points[c as usize]]).collect()
}

/// The same triangulation as [`triangles`], as indices into `points`.
///
/// Indices are unique vertices of the input polygon; duplicate, closing and collinear vertices are
/// skipped but never renumbered away, so `points.len()` stays the mesh's vertex count.
pub fn triangle_indices(points: &[[f32; 2]]) -> Vec<[u32; 3]> {
    let Some((mut poly, scale)) = clean(points) else {
        return Vec::new();
    };
    if poly.len() < 3 {
        return Vec::new();
    }
    // Area epsilon in squared coordinate units: below it the polygon carries no fill.
    let eps = 1e-6 * scale * scale;
    let area = signed_area(points, &poly);
    if area.abs() <= eps {
        return fan(&poly);
    }
    // Ear clipping assumes counter-clockwise vertices in the signed-area convention.
    if area < 0.0 {
        poly.reverse();
    }
    ear_clip(points, &poly, eps, false).unwrap_or_else(|| fan(&poly))
}

/// Triangulates the region inside `outer` and outside every contour in `holes`.
///
/// Indices address the caller's combined vertex list: `outer`'s points first, then each hole's
/// points in the order given, so one mesh shares its vertices across all the contours (the same
/// order a painter gets from iterating the outline and then the holes).
///
/// Each hole is stitched into the outer contour through its rightmost vertex: the joined outline
/// visits that vertex twice over a zero-width slit, so the region it bounds is exactly the outline
/// minus the holes. A hole with no clear line of sight to the outline is dropped (the outline
/// fills whole), which is the same thing the pre-hole painters did.
pub fn region_indices(outer: &[[f32; 2]], holes: &[&[[f32; 2]]]) -> Vec<[u32; 3]> {
    if holes.is_empty() {
        return triangle_indices(outer);
    }
    let mut points: Vec<[f32; 2]> = outer.to_vec();
    let mut rings: Vec<Vec<usize>> = Vec::with_capacity(holes.len());
    for hole in holes {
        let start = points.len();
        points.extend_from_slice(hole);
        if hole.len() >= 3 {
            rings.push((start..points.len()).collect());
        }
    }
    let Some((mut outline, scale)) = clean(outer) else {
        return Vec::new();
    };
    if outline.len() < 3 {
        return Vec::new();
    }
    let eps = 1e-6 * scale * scale;
    let len_eps = 1e-6 * scale;
    // One winding for the joined outline: counter-clockwise outside, clockwise for each hole, so
    // the stitched contour keeps the filled region on the same side all the way around.
    if signed_area(&points, &outline) < 0.0 {
        outline.reverse();
    }
    for ring in &mut rings {
        if signed_area(&points, ring) > 0.0 {
            ring.reverse();
        }
    }
    let base_outline = outline;
    let stitch = |order: &[usize], prefer_unused: bool| -> Option<Vec<[u32; 3]>> {
        let mut outline = base_outline.clone();
        let mut used_targets: Vec<usize> = Vec::new();
        for &ri in order {
            let ring = &rings[ri];
            let hinge = rightmost(&points, ring);
            let avoid: &[usize] = if prefer_unused { &used_targets } else { &[] };
            let Some(at) = bridge_target(&points, &outline, ring, hinge, len_eps, avoid) else { continue };
            used_targets.push(outline[at]);
            let h = ring.iter().position(|&v| v == hinge).unwrap_or(0);
            let back = outline[at];
            // The ring walked from its hinge and back to it, then the slit back onto the outline vertex
            // it started from: the joined outline bounds the ring on one side and nothing at all on the
            // zero-width bridge.
            let mut stitched = Vec::with_capacity(ring.len() + 2);
            stitched.extend_from_slice(&ring[h..]);
            stitched.extend_from_slice(&ring[..=h]);
            stitched.push(back);
            outline.splice(at + 1..at + 1, stitched);
        }
        ear_clip(&points, &outline, eps, true).or_else(|| {
            // A relaxed clip can succeed where the strict one is blocked by a hole vertex sitting
            // on an ear edge; it is only accepted when the triangles neither cover a hole nor
            // exceed the region's area.
            ear_clip(&points, &outline, eps, false).filter(|tris| region_matches_holes(&points, outer.len(), &rings, tris, eps))
        })
    };
    // Bridge order and target choice change how zero-width slits meet at shared vertices; try the
    // natural order, its reverse and rotations with both target policies before giving up.
    let n = rings.len();
    let mut orders: Vec<Vec<usize>> = vec![(0..n).collect()];
    if n > 1 {
        orders.push((0..n).rev().collect());
        for shift in 1..n {
            orders.push((0..n).map(|i| (i + shift) % n).collect());
        }
    }
    for order in &orders {
        for prefer_unused in [true, false] {
            if let Some(tris) = stitch(order, prefer_unused) {
                return tris;
            }
        }
    }
    // Never return an unconstrained fan over a holed region: it fills the holes and overlaps
    // itself. No mesh is better than a wrong fill when every slitting order failed.
    Vec::new()
}

/// The outline position the hole `ring` is stitched to: the nearest vertex to the right of `hinge`
/// with a clear line of sight, then (when none is to the right) the nearest one anywhere.
fn bridge_target(points: &[[f32; 2]], outline: &[usize], ring: &[usize], hinge: usize, len_eps: f32, used: &[usize]) -> Option<usize> {
    let from = points[hinge];
    let mut candidates: Vec<(u8, f32, usize)> = outline
        .iter()
        .enumerate()
        .map(|(at, &v)| {
            let q = points[v];
            let (dx, dy) = (q[0] - from[0], q[1] - from[1]);
            (u8::from(dx <= 0.0), dx.hypot(dy), at)
        })
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    // Prefer a target no earlier hole used: several holes can otherwise all bridge to the same
    // corner, leaving repeated bridge vertices on the joined outline.
    let pick = |candidates: &[(u8, f32, usize)], skip_used: bool| {
        candidates
            .iter()
            .copied()
            .find(|&(_, _, at)| (!skip_used || !used.contains(&outline[at])) && visible(points, outline, ring, from, outline[at], len_eps))
            .map(|(_, _, at)| at)
    };
    pick(&candidates, true).or_else(|| pick(&candidates, false))
}

/// The ring's rightmost vertex, uppermost on a tie: a slit from it to the right leaves the hole at
/// once instead of running along its boundary.
fn rightmost(points: &[[f32; 2]], ring: &[usize]) -> usize {
    let mut best = ring[0];
    for &v in ring {
        let (b, c) = (points[best], points[v]);
        if c[0] > b[0] || (c[0] == b[0] && c[1] < b[1]) {
            best = v;
        }
    }
    best
}

/// Whether the slit from `from` to the outline vertex `to` stays inside the region: its midpoint
/// lies in filled area rather than outside the outline or inside the hole, and the segment crosses
/// neither contour. Endpoints the two share never count as a crossing (the tests are strict).
fn visible(points: &[[f32; 2]], outline: &[usize], ring: &[usize], from: [f32; 2], to: usize, len_eps: f32) -> bool {
    let q = points[to];
    if (q[0] - from[0]).abs() <= len_eps && (q[1] - from[1]).abs() <= len_eps {
        return false;
    }
    let mid = [(from[0] + q[0]) * 0.5, (from[1] + q[1]) * 0.5];
    if !inside(points, outline, mid) || inside(points, ring, mid) {
        return false;
    }
    let clear = |contour: &[usize]| {
        contour.iter().enumerate().all(|(i, &a)| {
            let b = contour[(i + 1) % contour.len()];
            let (a, b) = (points[a], points[b]);
            // Strict crossing: a large global area epsilon misses real crossings in very thin
            // regions, which would stitch a self-intersecting outline.
            !(cross(a, b, from) * cross(a, b, q) < 0.0 && cross(from, q, a) * cross(from, q, b) < 0.0)
        })
    };
    clear(outline) && clear(ring)
}

/// Even-odd membership of `p` in the polygon `points[index]`.
fn inside(points: &[[f32; 2]], index: &[usize], p: [f32; 2]) -> bool {
    let mut inside = false;
    for i in 0..index.len() {
        let a = points[index[i]];
        let b = points[index[(i + 1) % index.len()]];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// Signed area (shoelace) of the polygon `points[index]`. Positive is counter-clockwise.
fn signed_area(points: &[[f32; 2]], index: &[usize]) -> f32 {
    let n = index.len();
    let Some(&first) = index.first() else { return 0.0 };
    let Some(origin) = points.get(first) else { return 0.0 };
    let (ox, oy) = (origin[0], origin[1]);
    let mut sum = 0.0;
    for i in 0..n {
        let a = points[index[i]];
        let b = points[index[(i + 1) % n]];
        // Subtract a reference vertex so large absolute coordinates do not cancel.
        sum += (a[0] - ox) * (b[1] - oy) - (b[0] - ox) * (a[1] - oy);
    }
    sum * 0.5
}

/// Twice the signed area of the triangle `o -> a -> b`; positive is a left turn.
///
/// The differences and products are evaluated in `f64`: with coordinates near 100, an `f32`
/// product loses enough precision that a near-collinear ear can be accepted and cover a vertex
/// outside the outline (`FlowChartMagneticTape`).
fn cross(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (ox, oy) = (f64::from(o[0]), f64::from(o[1]));
    let (ax, ay) = (f64::from(a[0]) - ox, f64::from(a[1]) - oy);
    let (bx, by) = (f64::from(b[0]) - ox, f64::from(b[1]) - oy);
    (ax * by - ay * bx) as f32
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
    dx * dx + dy * dy
}

/// Drops duplicate/collinear vertices (by index into `points`); returns them and the larger box
/// dimension.
fn clean(points: &[[f32; 2]]) -> Option<(Vec<usize>, f32)> {
    let first = *points.first()?;
    let (mut min, mut max) = (first, first);
    for &[x, y] in points {
        min = [min[0].min(x), min[1].min(y)];
        max = [max[0].max(x), max[1].max(y)];
    }
    let scale = (max[0] - min[0]).max(max[1] - min[1]);
    let dist_eps = 1e-6 * scale;
    let area_eps = 1e-6 * scale * scale;

    let mut poly = Vec::with_capacity(points.len());
    for (i, &p) in points.iter().enumerate() {
        if poly.last().is_none_or(|&j| dist2(p, points[j]) > dist_eps * dist_eps) {
            poly.push(i);
        }
    }
    // A closed outline may repeat its first point at the end.
    while poly.len() > 1 && dist2(points[poly[0]], points[poly[poly.len() - 1]]) <= dist_eps * dist_eps {
        poly.pop();
    }
    // Collinear vertices (flattened arcs, rectangles with midpoints) create zero-area ears that
    // ear clipping would never remove.
    while poly.len() > 3 {
        let mut removed = false;
        let mut i = 0;
        while i < poly.len() && poly.len() > 3 {
            let prev = points[poly[(i + poly.len() - 1) % poly.len()]];
            let cur = points[poly[i]];
            let next = points[poly[(i + 1) % poly.len()]];
            let edge = ((next[0] - prev[0]).powi(2) + (next[1] - prev[1]).powi(2)).max(f32::EPSILON);
            if cross(prev, cur, next).abs() <= area_eps.min(1e-6 * edge) {
                poly.remove(i);
                removed = true;
            } else {
                i += 1;
            }
        }
        if !removed {
            break;
        }
    }
    Some((poly, scale))
}

fn ear_clip(points: &[[f32; 2]], poly: &[usize], eps: f32, strict: bool) -> Option<Vec<[u32; 3]>> {
    let mut remaining: Vec<usize> = poly.to_vec();
    let mut out = Vec::with_capacity(poly.len().saturating_sub(2));
    while remaining.len() > 3 {
        let n = remaining.len();
        let mut found = None;
        for i in 0..n {
            let a = remaining[(i + n - 1) % n];
            let b = remaining[i];
            let c = remaining[(i + 1) % n];
            if is_ear(points, &remaining, (a, b, c), eps, strict) {
                found = Some((i, [a as u32, b as u32, c as u32]));
                break;
            }
        }
        let (i, tri) = found?;
        out.push(tri);
        remaining.remove(i);
    }
    out.push([remaining[0] as u32, remaining[1] as u32, remaining[2] as u32]);
    Some(out)
}

fn is_ear(points: &[[f32; 2]], remaining: &[usize], (a, b, c): (usize, usize, usize), eps: f32, strict: bool) -> bool {
    let (pa, pb, pc) = (points[a], points[b], points[c]);
    // Reflex and collinear corners are never ears (the polygon was made counter-clockwise).
    // Scale the convexity tolerance by the shortest local edge: a global area epsilon rejects
    // genuine thin ears on shapes such as a 100 x 0.1 frame.
    let edge = ((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2))
        .min((pb[0] - pc[0]).powi(2) + (pb[1] - pc[1]).powi(2))
        .min((pc[0] - pa[0]).powi(2) + (pc[1] - pa[1]).powi(2));
    let local_eps = eps.min(1e-6 * edge);
    if cross(pa, pb, pc) <= local_eps {
        return false;
    }
    let covers = |j: usize| {
        let p = points[j];
        if strict {
            // A region outline walks a hole's hinge vertex twice, at one and the same point. A
            // coincident copy of an ear corner does not block it; any other vertex inside the ear
            // or on one of its edges does, so an ear cannot swallow part of a hole.
            if p == pa || p == pb || p == pc {
                return false;
            }
            cross(pa, pb, p) >= -local_eps && cross(pb, pc, p) >= -local_eps && cross(pc, pa, p) >= -local_eps
        } else {
            point_in_triangle(p, pa, pb, pc, local_eps)
        }
    };
    remaining.iter().all(|&j| j == a || j == b || j == c || !covers(j))
}

fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2], eps: f32) -> bool {
    cross(a, b, p) >= -eps && cross(b, c, p) >= -eps && cross(c, a, p) >= -eps
}

/// Fan from the first vertex: the fallback that never loses the outline entirely.
fn fan(poly: &[usize]) -> Vec<[u32; 3]> {
    if poly.len() < 3 {
        return Vec::new();
    }
    (1..poly.len() - 1).map(|i| [poly[0] as u32, poly[i] as u32, poly[i + 1] as u32]).collect()
}

/// Whether the triangles fill exactly the outline minus the holes: no triangle's centroid lies in
/// a hole and the total area matches the region's area.
fn region_matches_holes(points: &[[f32; 2]], outer_len: usize, rings: &[Vec<usize>], tris: &[[u32; 3]], eps: f32) -> bool {
    let mut area = 0.0;
    for tri in tris {
        let (a, b, c) = (points[tri[0] as usize], points[tri[1] as usize], points[tri[2] as usize]);
        area += cross(a, b, c).abs() * 0.5;
        let centroid = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
        if rings.iter().any(|ring| inside(points, ring, centroid)) {
            return false;
        }
    }
    let outline_area = signed_area(points, &(0..outer_len).collect::<Vec<_>>()).abs();
    let hole_area = rings.iter().map(|ring| signed_area(points, ring).abs()).sum::<f32>();
    let expected = (outline_area - hole_area).max(0.0);
    (area - expected).abs() <= expected.abs() * 0.02 + eps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ShapePreset, geometry};

    #[test]
    fn star5_yields_n_minus_two_triangles_that_stay_inside_it() {
        let paths = geometry(ShapePreset::Star5, 100.0, 60.0);
        let polygon = &paths[0].points;
        assert!(paths[0].closed);
        assert_eq!(polygon.len(), 10, "5-point star has 10 vertices");

        let tris = triangles(polygon);
        assert_eq!(tris.len(), polygon.len() - 2);

        // A filled star covers its centre; what must not happen is a triangle bridging a notch.
        // Every ear's centroid lies in the star, and the ears tile its area exactly.
        for tri in &tris {
            let centroid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0];
            assert!(point_in_polygon(centroid, polygon), "triangle {tri:?} bridges outside the star");
        }
        let star_area = signed_area(polygon, &(0..polygon.len()).collect::<Vec<_>>()).abs();
        let ear_area: f32 = tris.iter().map(|t| cross(t[0], t[1], t[2]).abs() / 2.0).sum();
        assert!((star_area - ear_area).abs() < 1e-3, "star area {star_area}, ears {ear_area}");
    }

    fn point_in_polygon(p: [f32; 2], polygon: &[[f32; 2]]) -> bool {
        let n = polygon.len();
        let mut inside = false;
        for i in 0..n {
            let a = polygon[i];
            let b = polygon[(i + 1) % n];
            if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
                inside = !inside;
            }
        }
        inside
    }

    #[test]
    fn a_tiny_concave_outline_still_ear_clips() {
        let paths = geometry(ShapePreset::Corner, 0.001, 0.001);
        let polygon = &paths[0].points;
        let tris = triangles(polygon);
        assert!(!tris.is_empty(), "the tiny corner is triangulated");
        let filled: f32 = tris.iter().map(|t| cross(t[0], t[1], t[2]).abs() / 2.0).sum();
        let whole = ring_area(polygon);
        assert!((filled - whole).abs() <= whole * 1e-3, "concave ears tile the polygon area: {filled} vs {whole}");
        for tri in &tris {
            let centroid = [(tri[0][0] + tri[1][0] + tri[2][0]) / 3.0, (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0];
            assert!(point_in_polygon(centroid, polygon), "triangle {tri:?} bridges the missing corner");
        }
    }

    #[test]
    fn square_yields_two_triangles() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let tris = triangles(&square);
        assert_eq!(tris.len(), 2);
        let area: f32 = tris.iter().map(|t| cross(t[0], t[1], t[2]).abs() / 2.0).sum();
        assert!((area - 100.0).abs() < 1e-3);
    }

    #[test]
    fn duplicate_and_collinear_vertices_are_skipped() {
        let square = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 10.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]];
        let tris = triangle_indices(&square);
        assert_eq!(tris.len(), 2);
        // Indices point at the original, uncleaned vertex list.
        assert!(tris.iter().flatten().all(|&i| (i as usize) < square.len()));
    }

    #[test]
    fn clockwise_polygon_is_triangulated_too() {
        let square = [[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0]];
        assert_eq!(triangles(&square).len(), 2);
    }

    #[test]
    fn bowtie_falls_back_to_a_fan() {
        let bowtie = [[0.0, 0.0], [100.0, 100.0], [100.0, 0.0], [0.0, 100.0]];
        let tris = triangles(&bowtie);
        assert_eq!(tris, vec![[bowtie[0], bowtie[1], bowtie[2]], [bowtie[0], bowtie[2], bowtie[3]]]);
        assert_eq!(triangle_indices(&bowtie), vec![[0, 1, 2], [0, 2, 3]]);
    }

    #[test]
    fn short_outlines_yield_nothing() {
        assert!(triangles(&[]).is_empty());
        assert!(triangles(&[[0.0, 0.0]]).is_empty());
        assert!(triangles(&[[0.0, 0.0], [1.0, 1.0]]).is_empty());
    }

    /// The combined vertex list a caller builds: the outline first, then the holes in order.
    fn joined(outer: &[[f32; 2]], holes: &[&[[f32; 2]]]) -> Vec<[f32; 2]> {
        let mut points = outer.to_vec();
        for hole in holes {
            points.extend_from_slice(hole);
        }
        points
    }

    fn centroid(points: &[[f32; 2]], [a, b, c]: [u32; 3]) -> [f32; 2] {
        let (a, b, c) = (points[a as usize], points[b as usize], points[c as usize]);
        [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0]
    }

    fn area(points: &[[f32; 2]], tris: &[[u32; 3]]) -> f32 {
        tris.iter()
            .map(|&[a, b, c]| {
                let (a, b, c) = (points[a as usize], points[b as usize], points[c as usize]);
                cross(a, b, c).abs() / 2.0
            })
            .sum()
    }

    #[test]
    fn a_region_tiles_the_outline_minus_its_hole() {
        let outer = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let hole = [[25.0, 25.0], [75.0, 25.0], [75.0, 75.0], [25.0, 75.0]];
        let holes = [&hole[..]];
        let points = joined(&outer, &holes);
        let tris = region_indices(&outer, &holes);
        assert!(tris.iter().flatten().all(|&i| (i as usize) < points.len()), "indices stay in the joined list");
        assert!((area(&points, &tris) - 7_500.0).abs() < 1e-3, "the ring covers 100x100 minus 50x50");
        for &tri in &tris {
            let p = centroid(&points, tri);
            let in_hole = p[0] > 25.0 + 1e-3 && p[0] < 75.0 - 1e-3 && p[1] > 25.0 + 1e-3 && p[1] < 75.0 - 1e-3;
            assert!(!in_hole, "triangle {tri:?} at {p:?} covers the hole");
        }
        // A region without holes is the plain polygon triangulation.
        assert_eq!(region_indices(&outer, &[]), triangle_indices(&outer));
    }

    #[test]
    fn a_degenerate_hole_does_not_shift_later_hole_indices() {
        let outer = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let sliver = [[10.0, 10.0], [20.0, 20.0]];
        let hole = [[25.0, 25.0], [75.0, 25.0], [75.0, 75.0], [25.0, 75.0]];
        let holes = [&sliver[..], &hole[..]];
        let points = joined(&outer, &holes);
        let tris = region_indices(&outer, &holes);
        assert!(!tris.is_empty());
        assert!(tris.iter().flatten().all(|&i| (i as usize) < points.len()), "indices stay in the joined list");
        // The skipped 2-point hole owns indices 4..6 of the caller's list, so no triangle may use it.
        assert!(
            tris.iter().flatten().all(|&i| (i as usize) < 4 || (i as usize) >= 6),
            "triangles point at the valid hole, not the degenerate one: {tris:?}"
        );
        assert!((area(&points, &tris) - 7_500.0).abs() < 1e-3, "the ring covers 100x100 minus the valid hole");
    }

    #[test]
    fn every_preset_hole_stays_empty() {
        for preset in [ShapePreset::Donut, ShapePreset::Frame, ShapePreset::NoSmoking] {
            let paths = geometry(preset, 100.0, 100.0);
            let outline = paths.iter().position(|p| p.closed && !p.hole).expect("a filled outline");
            let holes = crate::holes(&paths, outline);
            assert!(!holes.is_empty(), "{preset:?} keeps its hole contour");
            let outer = paths[outline].points.as_slice();
            let rings: Vec<&[[f32; 2]]> = holes.iter().map(|&j| paths[j].points.as_slice()).collect();
            let tris = region_indices(outer, &rings);
            let points = joined(outer, &rings);
            let filled = area(&points, &tris);
            let whole = ring_area(outer);
            let cut: f32 = rings.iter().map(|r| ring_area(r)).sum();
            assert!((filled - (whole - cut)).abs() <= 1e-3 * whole, "{preset:?}: filled {filled}, expected {}", whole - cut);
            for ring in &rings {
                let shape: Vec<usize> = (0..ring.len()).collect();
                for &tri in &tris {
                    let p = centroid(&points, tri);
                    assert!(!inside(ring, &shape, p), "{preset:?}: the triangle {tri:?} at {p:?} covers its hole");
                }
            }
        }
    }

    /// The area a closed contour bounds, in its own coordinates.
    fn ring_area(points: &[[f32; 2]]) -> f32 {
        signed_area(points, &(0..points.len()).collect::<Vec<_>>()).abs()
    }
}

#[test]
fn multiple_holes_sharing_a_bridge_vertex_keep_their_region() {
    let outer = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
    let a = [[5.0, 5.0], [15.0, 5.0], [15.0, 15.0], [5.0, 15.0]];
    let b = [[5.0, 25.0], [15.0, 25.0], [15.0, 35.0], [5.0, 35.0]];
    let tris = region_indices(&outer, &[&a, &b]);
    let mut points = outer.to_vec();
    points.extend_from_slice(&a);
    points.extend_from_slice(&b);
    let in_tri = |p: [f32; 2], t: [[f32; 2]; 3]| {
        let d = |u: [f32; 2], v: [f32; 2]| (u[0] - p[0]) * (v[1] - p[1]) - (u[1] - p[1]) * (v[0] - p[0]);
        let (d1, d2, d3) = (d(t[0], t[1]), d(t[1], t[2]), d(t[2], t[0]));
        (d1 > 1e-4 && d2 > 1e-4 && d3 > 1e-4) || (d1 < -1e-4 && d2 < -1e-4 && d3 < -1e-4)
    };
    let mut area = 0.0;
    for tri in &tris {
        let t = [points[tri[0] as usize], points[tri[1] as usize], points[tri[2] as usize]];
        assert!(!in_tri([10.0, 10.0], t) && !in_tri([10.0, 30.0], t), "triangle covers a hole: {t:?}");
        area += cross(t[0], t[1], t[2]).abs() * 0.5;
    }
    assert!((area - 9800.0).abs() < 1e-2, "area is outer minus both holes, got {area}");
}

#[test]
fn wide_no_smoking_region_keeps_both_holes() {
    let paths = crate::geometry(crate::ShapePreset::NoSmoking, 100.0, 10.0);
    let outer = &paths[0].points;
    let holes: Vec<&[[f32; 2]]> = paths.iter().skip(1).filter(|p| p.hole).map(|p| p.points.as_slice()).collect();
    assert_eq!(holes.len(), 2, "No Smoking has two segment holes");
    let tris = region_indices(outer, &holes);
    let mut points = outer.clone();
    let mut hole_indices = Vec::new();
    for hole in &holes {
        let start = points.len();
        points.extend_from_slice(hole);
        hole_indices.push((start..points.len()).collect::<Vec<_>>());
    }
    let identity = |n: usize| (0..n).collect::<Vec<_>>();
    let expected = signed_area(outer, &identity(outer.len())).abs() - holes.iter().map(|h| signed_area(h, &identity(h.len())).abs()).sum::<f32>();
    let mut area = 0.0;
    for tri in &tris {
        let p = [points[tri[0] as usize], points[tri[1] as usize], points[tri[2] as usize]];
        area += cross(p[0], p[1], p[2]).abs() * 0.5;
        let centroid = [(p[0][0] + p[1][0] + p[2][0]) / 3.0, (p[0][1] + p[1][1] + p[2][1]) / 3.0];
        for hi in &hole_indices {
            assert!(!inside(&points, hi, centroid), "triangle {p:?} covers a hole at {centroid:?}");
        }
    }
    assert!((area - expected).abs() < 0.05, "area {area} should be outer minus both holes {expected}");
}

#[test]
fn a_thin_no_smoking_region_still_fills() {
    for (w, h) in [(1.5f32, 1000.0f32), (100.0, 0.01)] {
        let paths = crate::geometry(crate::ShapePreset::NoSmoking, w, h);
        let outer = &paths[0].points;
        let holes: Vec<&[[f32; 2]]> = paths.iter().skip(1).filter(|p| p.hole).map(|p| p.points.as_slice()).collect();
        let tris = region_indices(outer, &holes);
        assert!(!tris.is_empty(), "the thin region still triangulates at {w}x{h}");
        let mut points = outer.clone();
        let mut hole_indices = Vec::new();
        for hole in &holes {
            let start = points.len();
            points.extend_from_slice(hole);
            hole_indices.push((start..points.len()).collect::<Vec<_>>());
        }
        let identity = |n: usize| (0..n).collect::<Vec<_>>();
        let expected = signed_area(outer, &identity(outer.len())).abs() - holes.iter().map(|h| signed_area(h, &identity(h.len())).abs()).sum::<f32>();
        let mut area = 0.0;
        for tri in &tris {
            let p = [points[tri[0] as usize], points[tri[1] as usize], points[tri[2] as usize]];
            area += cross(p[0], p[1], p[2]).abs() * 0.5;
            let centroid = [(p[0][0] + p[1][0] + p[2][0]) / 3.0, (p[0][1] + p[1][1] + p[2][1]) / 3.0];
            for hi in &hole_indices {
                assert!(!inside(&points, hi, centroid), "triangle {p:?} covers a hole at {centroid:?}");
            }
        }
        assert!((area - expected).abs() < expected.abs() * 0.02 + 0.5, "area {area} should be {expected} at {w}x{h}");
    }
}

#[test]
fn a_hole_vertex_on_an_ear_edge_still_blocks_the_ear() {
    let outer = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
    let hole = [[46.0, 57.0], [42.0, 73.0], [41.0, 41.0]];
    let tris = region_indices(&outer, &[&hole]);
    let mut points = outer.to_vec();
    points.extend_from_slice(&hole);
    let contains = |p: [f32; 2], [a, b, c]: [[f32; 2]; 3]| {
        let d = |u: [f32; 2], v: [f32; 2]| (u[0] - v[0]) * (p[1] - v[1]) - (u[1] - v[1]) * (p[0] - v[0]);
        let (d1, d2, d3) = (d(a, b), d(b, c), d(c, a));
        (d1 > 0.0 && d2 > 0.0 && d3 > 0.0) || (d1 < 0.0 && d2 < 0.0 && d3 < 0.0)
    };
    let mut area = 0.0f32;
    for tri in &tris {
        let t = [points[tri[0] as usize], points[tri[1] as usize], points[tri[2] as usize]];
        assert!(!contains([44.0, 52.0], t), "triangle {t:?} covers part of the hole");
        area += cross(t[0], t[1], t[2]).abs() * 0.5;
    }
    assert!((area - (10_000.0 - 72.0)).abs() < 1.0, "outer minus hole area, got {area}");
}

#[test]
fn magnetic_tape_triangles_do_not_cover_a_point_outside_the_outline() {
    let paths = crate::geometry(crate::ShapePreset::FlowChartMagneticTape, 100.0, 100.0);
    let outline = paths.iter().find(|p| p.closed && !p.hole).expect("a filled outline");
    let polygon = &outline.points;
    let probe = [88.0, 83.0];
    let index: Vec<usize> = (0..polygon.len()).collect();
    assert!(!inside(polygon, &index, probe), "the probe lies outside the outline");
    let tris = triangle_indices(polygon);
    assert!(!tris.is_empty(), "the outline is triangulated");
    for tri in &tris {
        let t = [polygon[tri[0] as usize], polygon[tri[1] as usize], polygon[tri[2] as usize]];
        assert!(!point_in_triangle(probe, t[0], t[1], t[2], 0.0), "triangle {t:?} covers the outside probe {probe:?}");
    }
}

#[test]
fn signed_area_is_translation_stable() {
    let polygon = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.6, 1.0], [0.6, 0.4], [0.4, 0.4], [0.4, 1.0], [0.0, 1.0]];
    let index: Vec<usize> = (0..polygon.len()).collect();
    let area = signed_area(&polygon, &index);
    let shifted: Vec<[f32; 2]> = polygon.iter().map(|[x, y]| [x + 10_000.0, y + 10_000.0]).collect();
    assert!(area.abs() > 0.8, "base area: {area}");
    assert!((signed_area(&shifted, &index) - area).abs() < 1e-3, "translation keeps the area");
}
