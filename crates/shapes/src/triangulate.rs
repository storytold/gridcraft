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
    ear_clip(points, &poly, eps).unwrap_or_else(|| fan(&poly))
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
            if cross(prev, cur, next).abs() <= area_eps {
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

fn ear_clip(points: &[[f32; 2]], poly: &[usize], eps: f32) -> Option<Vec<[u32; 3]>> {
    let mut remaining: Vec<usize> = poly.to_vec();
    let mut out = Vec::with_capacity(poly.len().saturating_sub(2));
    while remaining.len() > 3 {
        let n = remaining.len();
        let mut found = None;
        for i in 0..n {
            let a = remaining[(i + n - 1) % n];
            let b = remaining[i];
            let c = remaining[(i + 1) % n];
            if is_ear(points, &remaining, (a, b, c), eps) {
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

fn is_ear(points: &[[f32; 2]], remaining: &[usize], (a, b, c): (usize, usize, usize), eps: f32) -> bool {
    let (pa, pb, pc) = (points[a], points[b], points[c]);
    // Reflex and collinear corners are never ears (the polygon was made counter-clockwise).
    if cross(pa, pb, pc) <= eps {
        return false;
    }
    remaining
        .iter()
        .all(|&j| j == a || j == b || j == c || !point_in_triangle(points[j], pa, pb, pc, eps))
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
            let centroid = [
                (tri[0][0] + tri[1][0] + tri[2][0]) / 3.0,
                (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0,
            ];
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
}
