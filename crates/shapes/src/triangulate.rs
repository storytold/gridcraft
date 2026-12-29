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
    ear_clip(points, &poly, false).unwrap_or_else(|| fan(&poly))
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
        // Every supplied hole keeps its vertex offsets even when it is too short to form a ring:
        // indices for the following holes address the caller's combined vertex list.
        let start = points.len();
        points.extend_from_slice(hole);
        if hole.len() < 3 {
            continue;
        }
        rings.push((start..points.len()).collect());
    }
    let Some((mut outline, scale)) = clean(outer) else {
        return Vec::new();
    };
    if outline.len() < 3 {
        return Vec::new();
    }
    // Length tolerance for the bridge endpoints and crossing tests, in coordinate units.
    let eps = 1e-6 * scale;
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
    for ri in 0..rings.len() {
        let ring = rings[ri].clone();
        let hinge = rightmost(&points, &ring);
        let Some(at) = bridge_target(&points, &outline, &ring, hinge, eps, &rings) else { continue };
        let h = ring.iter().position(|&v| v == hinge).unwrap_or(0);
        // Several holes can bridge to the same contour vertex; insert each slit in the angular
        // sector at that vertex where its hinge direction belongs, so slits around a shared vertex
        // stay radially ordered instead of nesting across each other.
        let at = insertion_position(&points, &outline, outline[at], points[hinge], at);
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
    ear_clip(&points, &outline, true).unwrap_or_else(|| fan(&outline))
}

/// Chooses which occurrence of `target` in `outline` should receive the slit toward `hinge`.
/// Existing stitched holes split the interior angle at `target` into sectors, one per occurrence;
/// the new slit belongs in the sector that contains its direction. Falls back to `fallback`.
fn insertion_position(points: &[[f32; 2]], outline: &[usize], target: usize, hinge: [f32; 2], fallback: usize) -> usize {
    let n = outline.len();
    let angle = |q: [f32; 2], p: [f32; 2]| (p[1] - q[1]).atan2(p[0] - q[0]);
    for (pos, &v) in outline.iter().enumerate() {
        if v != target {
            continue;
        }
        let q = points[v];
        let next = points[outline[(pos + 1) % n]];
        let prev = points[outline[(pos + n - 1) % n]];
        let delta = |a: f32, b: f32| (b - a).rem_euclid(std::f32::consts::TAU);
        let sector = delta(angle(q, next), angle(q, prev));
        if delta(angle(q, next), angle(q, hinge)) <= sector + 1e-5 {
            return pos;
        }
    }
    fallback
}

/// The outline position the hole `ring` is stitched to: the nearest vertex to the right of `hinge`
/// with a clear line of sight, then (when none is to the right) the nearest one anywhere.
fn bridge_target(points: &[[f32; 2]], outline: &[usize], ring: &[usize], hinge: usize, eps: f32, all_rings: &[Vec<usize>]) -> Option<usize> {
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
    candidates.into_iter().find(|&(_, _, at)| visible(points, outline, ring, from, outline[at], eps, all_rings)).map(|(_, _, at)| at)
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
fn visible(points: &[[f32; 2]], outline: &[usize], ring: &[usize], from: [f32; 2], to: usize, eps: f32, all_rings: &[Vec<usize>]) -> bool {
    let q = points[to];
    if (q[0] - from[0]).abs() <= eps && (q[1] - from[1]).abs() <= eps {
        return false;
    }
    let mid = [(from[0] + q[0]) * 0.5, (from[1] + q[1]) * 0.5];
    if !inside(points, outline, mid) || inside(points, ring, mid) {
        return false;
    }
    // The side test is normalized by its edge lengths: the cross product is an area (length²),
    // and comparing it against a fixed area epsilon rejects thin shapes whose real crossings are
    // small. A sine product below `-1e-9` is a strict crossing that touches neither endpoint.
    let side = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        let len = (dist2(o, a) * dist2(o, b)).sqrt();
        if len <= 0.0 { 0.0 } else { cross(o, a, b) / len }
    };
    let proper = |a: [f32; 2], b: [f32; 2]| side(from, q, a) * side(from, q, b) < -1e-9 && side(a, b, from) * side(a, b, q) < -1e-9;
    // A bridge continuing a hole edge's line would leave a collinear hinge that ear clipping drops,
    // destroying the zero-width slit along that edge.
    let hpos = ring.iter().position(|&v| points[v] == from).unwrap_or(0);
    // Walk past repeated closing points to the next distinct vertex in each direction.
    let neighbor = |step: isize| -> Option<[f32; 2]> {
        (1..ring.len()).find_map(|k| {
            let idx = (hpos as isize + step * k as isize).rem_euclid(ring.len() as isize) as usize;
            let p = points[ring[idx]];
            ((p[0] - from[0]).abs() > eps || (p[1] - from[1]).abs() > eps).then_some(p)
        })
    };
    if [neighbor(1), neighbor(-1)].into_iter().flatten().any(|n| side(from, q, n).abs() <= 1e-6) {
        return false;
    }
    let clear = |contour: &[usize]| {
        contour.iter().enumerate().all(|(i, &a)| {
            let b = contour[(i + 1) % contour.len()];
            !proper(points[a], points[b])
        })
    };
    clear(outline) && all_rings.iter().all(|r| clear(r))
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
    let mut sum = 0.0;
    for i in 0..n {
        let a = points[index[i]];
        let b = points[index[(i + 1) % n]];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum * 0.5
}

/// Twice the signed area of the triangle `o -> a -> b`; positive is a left turn.
fn cross(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
    dx * dx + dy * dy
}

/// A corner tolerance proportional to the two edge lengths: `cross` is an area (length²), so a
/// fixed epsilon scaled by the outline's bounding box rejects valid corners of thin shapes (a
/// 4096×8 frame's one-unit inset has cross products of 6–8 against an epsilon near 17).
/// `1e-6` of the adjacent edge lengths' product still drops collinear points while preserving any
/// real corner.
fn corner_tol(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    1e-6 * (dist2(o, a) * dist2(o, b)).sqrt()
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
    let scale = (max[0] - min[0]).max(max[1] - min[1]).max(1.0);
    let dist_eps = 1e-6 * scale;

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
            if cross(prev, cur, next).abs() <= corner_tol(cur, prev, next) {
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

fn ear_clip(points: &[[f32; 2]], poly: &[usize], strict: bool) -> Option<Vec<[u32; 3]>> {
    let mut remaining: Vec<usize> = poly.to_vec();
    let mut out = Vec::with_capacity(poly.len().saturating_sub(2));
    while remaining.len() > 3 {
        // Clipping an ear can expose collinear or duplicate vertices (a bridge slit meeting an
        // existing contour point); drop them so the next ear is not blocked by a zero-area corner.
        drop_collinear(points, &mut remaining);
        if remaining.len() <= 3 {
            break;
        }
        let n = remaining.len();
        let mut found = None;
        for i in 0..n {
            let a = remaining[(i + n - 1) % n];
            let b = remaining[i];
            let c = remaining[(i + 1) % n];
            if is_ear(points, &remaining, (a, b, c), strict) {
                found = Some((i, [a as u32, b as u32, c as u32]));
                break;
            }
        }
        let (i, tri) = found?;
        out.push(tri);
        remaining.remove(i);
    }
    if remaining.len() == 3 {
        out.push([remaining[0] as u32, remaining[1] as u32, remaining[2] as u32]);
    }
    Some(out)
}

/// Removes consecutive duplicate and collinear vertices from the remaining contour.
fn drop_collinear(points: &[[f32; 2]], remaining: &mut Vec<usize>) {
    let mut changed = true;
    while changed && remaining.len() > 3 {
        changed = false;
        let mut i = 0;
        while i < remaining.len() && remaining.len() > 3 {
            let n = remaining.len();
            let (a, b, c) = (remaining[(i + n - 1) % n], remaining[i], remaining[(i + 1) % n]);
            let (pa, pb, pc) = (points[a], points[b], points[c]);
            if dist2(pa, pb) <= 1e-12 || dist2(pb, pc) <= 1e-12 || cross(pa, pb, pc).abs() <= corner_tol(pb, pa, pc) {
                remaining.remove(i);
                changed = true;
            } else {
                i += 1;
            }
        }
    }
}

fn is_ear(points: &[[f32; 2]], remaining: &[usize], (a, b, c): (usize, usize, usize), strict: bool) -> bool {
    let (pa, pb, pc) = (points[a], points[b], points[c]);
    // Reflex and collinear corners are never ears (the polygon was made counter-clockwise). The
    // tolerance follows the corner's own edges, so a thin shape's valid ears survive.
    let ear_tol = corner_tol(pa, pb, pc);
    if cross(pa, pb, pc) <= ear_tol {
        return false;
    }
    let covers = |j: usize| {
        let p = points[j];
        if strict {
            // A region outline walks a hole's hinge vertex twice, at one and the same point.
            // Coincident corner vertices are ignored, but any other vertex on or inside the
            // closed ear blocks clipping (a hole vertex on an ear's diagonal would overlap).
            let same = |q: [f32; 2]| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) <= 1e-12;
            !(same(pa) || same(pb) || same(pc))
                && cross(pa, pb, p) >= -corner_tol(pa, pb, p)
                && cross(pb, pc, p) >= -corner_tol(pb, pc, p)
                && cross(pc, pa, p) >= -corner_tol(pc, pa, p)
        } else {
            point_in_triangle(p, pa, pb, pc, ear_tol)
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
    fn a_short_hole_keeps_the_vertex_offsets_of_later_holes() {
        let outer = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let short = [[10.0f32, 10.0], [20.0, 20.0]];
        let hole = [[25.0f32, 25.0], [75.0, 25.0], [75.0, 75.0], [25.0, 75.0]];
        let tris = region_indices(&outer, &[&short, &hole]);
        let points = joined(&outer, &[&short, &hole]);
        let filled = area(&points, &tris);
        assert!((filled - 7500.0).abs() < 1e-3, "filled area {filled}, expected 7500");
    }

    #[test]
    fn a_thin_frame_keeps_its_hole_and_area() {
        // A 4096×8 Frame has a one-unit inset: its ear cross products are 6-8, far below a
        // bounding-box-scaled area tolerance near 17, which dropped the hole and fanned across
        // the transparent centre.
        let paths = geometry(ShapePreset::Frame, 4096.0, 8.0);
        let outline = paths.iter().position(|p| p.closed && !p.hole).expect("a filled outline");
        let holes = crate::holes(&paths, outline);
        assert!(!holes.is_empty(), "the frame keeps its hole contour");
        let outer = paths[outline].points.as_slice();
        let rings: Vec<&[[f32; 2]]> = holes.iter().map(|&j| paths[j].points.as_slice()).collect();
        let tris = region_indices(outer, &rings);
        let points = joined(outer, &rings);
        let filled = area(&points, &tris);
        let whole = ring_area(outer);
        let cut: f32 = rings.iter().map(|r| ring_area(r)).sum();
        assert!((filled - (whole - cut)).abs() <= 1e-3 * whole, "filled {filled}, expected {}", whole - cut);
        for &tri in &tris {
            let p = centroid(&points, tri);
            let in_hole = p[0] > 1.0 + 1e-3 && p[0] < 4095.0 - 1e-3 && p[1] > 1.0 + 1e-3 && p[1] < 7.0 - 1e-3;
            assert!(!in_hole, "triangle {tri:?} at {p:?} covers the frame's transparent centre");
        }
    }

    fn triangles_overlap(points: &[[f32; 2]], a: [u32; 3], b: [u32; 3]) -> bool {
        let (ta, tb) = (a.map(|i| points[i as usize]), b.map(|i| points[i as usize]));
        let axes = |tri: [[f32; 2]; 3]| -> [[f32; 2]; 3] {
            let mut axes = [[0.0; 2]; 3];
            for i in 0..3 {
                let (p, q) = (tri[i], tri[(i + 1) % 3]);
                axes[i] = [-(q[1] - p[1]), q[0] - p[0]];
            }
            axes
        };
        let (axes_a, axes_b) = (axes(ta), axes(tb));
        for axis in axes_a.into_iter().chain(axes_b) {
            if axis == [0.0, 0.0] {
                continue;
            }
            let proj = |p: [f32; 2]| axis[0] * p[0] + axis[1] * p[1];
            let span =
                |tri: [[f32; 2]; 3]| tri.iter().map(|&p| proj(p)).fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let ((a0, a1), (b0, b1)) = (span(ta), span(tb));
            if a1 <= b0 + 1e-4 || b1 <= a0 + 1e-4 {
                return false;
            }
        }
        true
    }

    #[test]
    fn a_bridge_does_not_cross_a_later_hole() {
        let outer = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let a = [[20.0f32, 40.0], [40.0, 40.0], [40.0, 60.0], [20.0, 60.0]];
        let b = [[60.0f32, 20.0], [80.0, 20.0], [80.0, 40.0], [60.0, 40.0]];
        for holes in [[&a[..], &b[..]], [&b[..], &a[..]]] {
            let points = joined(&outer, &holes);
            let tris = region_indices(&outer, &holes);
            let filled = area(&points, &tris);
            assert!((filled - 9_200.0).abs() < 1e-3, "filled {filled}, expected 10000 minus two 400-area holes");
        }
    }

    #[test]
    fn a_hole_with_a_repeated_closing_point_keeps_its_area() {
        let outer = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let hole = [[75.0f32, 25.0], [75.0, 75.0], [25.0, 75.0], [25.0, 25.0], [75.0, 25.0]];
        let holes = [&hole[..]];
        let points = joined(&outer, &holes);
        let tris = region_indices(&outer, &holes);
        let filled = area(&points, &tris);
        assert!((filled - 7_500.0).abs() < 1e-3, "filled {filled}, expected 10000 minus the 50x50 hole");
    }

    #[test]
    fn a_repeated_closing_point_still_checks_the_next_distinct_hinge_neighbor() {
        let outer = [[0.0f32, 0.0], [75.0, 0.0], [75.0, -20.0], [100.0, -20.0], [100.0, 100.0], [0.0, 100.0]];
        let hole = [[75.0f32, 25.0], [75.0, 75.0], [25.0, 75.0], [25.0, 25.0], [75.0, 25.0]];
        let holes = [&hole[..]];
        let points = joined(&outer, &holes);
        let tris = region_indices(&outer, &holes);
        let filled = area(&points, &tris);
        assert!((filled - 8_000.0).abs() < 1e-3, "filled {filled}, expected 10500 minus the 2500 hole");
    }

    #[test]
    fn tiny_holes_in_a_square_tile_without_a_fan_fallback() {
        let outer = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let first = [[15.0f32, 5.0], [16.0, 5.0], [16.0, 6.0], [15.0, 6.0]];
        let second = [[65.0f32, 15.0], [76.0, 15.0], [76.0, 16.0], [65.0, 16.0]];
        for holes in [[&first[..], &second[..]], [&second[..], &first[..]]] {
            let points = joined(&outer, &holes);
            let tris = region_indices(&outer, &holes);
            let filled = area(&points, &tris);
            assert!((filled - 9_988.0).abs() < 1e-3, "filled {filled}, expected 10000 minus 1 and 11");
        }
    }

    #[test]
    fn a_stitched_hole_remains_a_bridge_target() {
        let outer = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let first = [[72.0f32, 52.0], [91.0, 52.0], [91.0, 59.0], [72.0, 59.0]];
        let second = [[27.0f32, 80.0], [32.0, 80.0], [32.0, 88.0], [27.0, 88.0]];
        for holes in [[&first[..], &second[..]], [&second[..], &first[..]]] {
            let points = joined(&outer, &holes);
            let tris = region_indices(&outer, &holes);
            let filled = area(&points, &tris);
            assert!((filled - 9_827.0).abs() < 1e-3, "filled {filled}, expected 10000 minus 133 and 40");
        }
    }

    #[test]
    fn three_holes_in_a_square_keep_their_area_without_overlap() {
        let outer = [[0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let square = |x: f32, y: f32| [[x, y], [x + 5.0, y], [x + 5.0, y + 5.0], [x, y + 5.0]];
        let holes = [square(17.0, 66.0), square(31.0, 8.0), square(61.0, 78.0)];
        let rings: Vec<&[[f32; 2]]> = holes.iter().map(|h| h.as_slice()).collect();
        let points = joined(&outer, &rings);
        let tris = region_indices(&outer, &rings);
        let filled = area(&points, &tris);
        assert!((filled - 9_925.0).abs() < 1e-3, "filled {filled}, expected 9925 (10000 minus three 25-area holes)");
        for (i, &a) in tris.iter().enumerate() {
            for &b in &tris[i + 1..] {
                assert!(!triangles_overlap(&points, a, b), "triangles {a:?} and {b:?} overlap");
            }
        }
        for &tri in &tris {
            let p = centroid(&points, tri);
            for hole in &holes {
                let in_hole = p[0] > hole[0][0] + 1e-3 && p[0] < hole[1][0] - 1e-3 && p[1] > hole[0][1] + 1e-3 && p[1] < hole[2][1] - 1e-3;
                assert!(!in_hole, "triangle {tri:?} at {p:?} covers the hole at {:?}", hole[0]);
            }
        }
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
