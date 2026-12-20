//! Painting a cell gradient with egui's mesh painter.

use egui::{Color32, Mesh, Painter, Rect, pos2};
use gridcraft_engine::model::{GradientFill, GradientKind, Theme};

/// Cap on linear-gradient columns (one per stop transition). A hostile gradient with more stops
/// than this is subsampled evenly, keeping every cell's mesh bounded.
const MAX_LINEAR_COLUMNS: usize = 65;
/// Cap on lines per axis of a path-gradient grid (base samples plus stop-transition lines).
/// Bounds the mesh grid at `MAX_PATH_LINES * MAX_PATH_LINES` vertices per cell.
const MAX_PATH_LINES: usize = 33;
/// Extra vertices the fan centres may add on top of the grid, kept as a separate budget so a
/// saturated grid still gets its bent quads sampled.
const MAX_PATH_FAN_VERTICES: usize = MAX_PATH_LINES * MAX_PATH_LINES / 2;

/// Paints `gradient` across `rect`.
///
/// The mesh includes every gradient stop's transition, so a narrow band between nearby stops
/// (e.g. white stops at 0, 0.51, 0.53 and 1 with black at 0.52) keeps vertices of its own colour
/// instead of vanishing between uniform samples. Linear gradients are tessellated in the gradient
/// direction and clipped to `rect`; path gradients keep a uniform grid plus the stop crossings of
/// each axis.
///
/// `mirror_x` reflects the colours across `rect`'s vertical centre line: a right-to-left sheet
/// mirrors the grid's geometry, and the gradient's colour axis has to follow it.
pub fn paint_rect(painter: &Painter, rect: Rect, gradient: &GradientFill, theme: &Theme, mirror_x: bool) {
    if !(rect.is_finite() && rect.is_positive()) {
        return;
    }
    // Resolve once per cell: sampling every vertex must not allocate.
    let stops = gradient.resolved_stops(theme);
    if stops.is_empty() {
        return;
    }
    let mesh = tessellate(rect, gradient, &stops, mirror_x);
    if mesh.indices.is_empty() {
        return;
    }
    // Linear tessellation extends the grid outside `rect` (its rotated bounding box): clip it.
    painter.with_clip_rect(rect).add(mesh);
}

fn segments(len: f32) -> usize {
    ((len / 8.0).ceil() as usize).clamp(2, 16)
}

/// Sorts and merges coincident sample positions within the rounding tolerance.
fn sorted_unique(mut lines: Vec<f64>) -> Vec<f64> {
    lines.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    lines.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    lines
}

/// Evenly reduces `lines` to at most `max`, but always keeps the `keep` positions (a stop whose
/// colour changes) and the two ends: the cap must not drop the one dark stop in a long ramp.
fn capped_lines_keeping(lines: Vec<f64>, keep: &[f64], max: usize) -> Vec<f64> {
    let lines = sorted_unique(lines);
    if lines.len() <= max {
        return lines;
    }
    // Both ends are reserved first: sampling the retained stops alone can leave the last slot on a
    // duplicate and drop position 1 from the ramp entirely.
    let mut chosen: Vec<f64> = vec![0.0];
    let room = max.saturating_sub(2).max(1);
    let mut middle: Vec<f64> = lines.iter().copied().filter(|t| *t > 0.0 && *t < 1.0 && keep.iter().any(|k| (*k - *t).abs() <= 1e-12)).collect();
    if middle.len() > room {
        let step = (middle.len() - 1) as f64 / (room - 1).max(1) as f64;
        middle = (0..room).map(|i| middle[(i as f64 * step).round() as usize]).collect();
    }
    chosen.extend(middle);
    if chosen.len() < max {
        let need = max - chosen.len();
        let step = (lines.len() - 1) as f64 / (need.max(1)) as f64;
        for i in 0..need {
            chosen.push(lines[(i as f64 * step).round() as usize]);
        }
    }
    chosen.push(1.0);
    chosen.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    chosen.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    if chosen.len() > max {
        chosen.truncate(max);
        if chosen.last() != Some(&1.0) {
            chosen[max - 1] = 1.0;
        }
    }
    chosen
}

/// Like [`capped_lines_keeping`], but every retained position travels with its group: a hard
/// step's contour and both side samples are kept or dropped together, never split by the cap.
fn capped_lines_keeping_groups(lines: Vec<f64>, groups: &[Vec<f64>], max: usize) -> Vec<f64> {
    let lines = sorted_unique(lines);
    if lines.len() <= max {
        return lines;
    }
    let mut chosen: Vec<f64> = vec![0.0];
    for group in groups {
        // Count only coordinates not already retained: coincident stops produce identical
        // groups, and duplicates must not consume the budget before the final dedup.
        let mut inside: Vec<f64> =
            group.iter().copied().filter(|t| *t > 0.0 && *t < 1.0 && !chosen.iter().any(|c| (*c - *t).abs() <= 1e-9)).collect();
        inside.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        inside.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
        if inside.is_empty() || chosen.len() + inside.len() >= max {
            continue;
        }
        chosen.extend(inside);
    }
    if chosen.len() < max {
        let need = max.saturating_sub(chosen.len() + 1);
        let step = (lines.len() - 1) as f64 / (need.max(1)) as f64;
        for i in 0..need {
            chosen.push(lines[(i as f64 * step).round() as usize]);
        }
    }
    chosen.push(1.0);
    chosen.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    chosen.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    if chosen.len() > max {
        chosen.truncate(max);
        if chosen.last() != Some(&1.0) {
            chosen[max - 1] = 1.0;
        }
    }
    chosen
}

/// Evenly reduces `columns` to at most `max`, keeping the ends and every column where the colour
/// changes, so a cap cannot average a lone black band away.
fn capped_columns(columns: Vec<(f64, [u8; 3])>, max: usize) -> Vec<(f64, [u8; 3])> {
    if columns.len() <= max {
        return columns;
    }
    let n = columns.len();
    let mut chosen: Vec<usize> = vec![0];
    // A hard transition is the pair (left colour, right colour); keep both or neither, so the
    // cap never leaves only the B column and blends A into B across the preceding span.
    for i in 1..n {
        // Only a coincident-position colour change is a hard step (left/right of one stop); an
        // ordinary ramp change is handled by the even fill and must not eat the pair budget.
        if columns[i].1 == columns[i - 1].1 || (columns[i].0 - columns[i - 1].0).abs() > 1e-12 {
            continue;
        }
        let mut pair = vec![i - 1, i];
        pair.retain(|idx| !chosen.contains(idx));
        pair.dedup();
        if !pair.is_empty() && chosen.len() + pair.len() < max {
            chosen.extend(pair);
        }
    }
    if chosen.len() < max {
        let need = max.saturating_sub(chosen.len() + 1);
        let step = (n - 1) as f64 / (need.max(1)) as f64;
        for i in 0..need {
            chosen.push((i as f64 * step).round() as usize);
        }
    }
    chosen.push(n - 1);
    chosen.sort_unstable();
    chosen.dedup();
    if chosen.len() > max {
        let last = n - 1;
        chosen.truncate(max);
        if chosen.last() != Some(&last) {
            chosen[max - 1] = last;
        }
    }
    chosen.into_iter().map(|i| columns[i]).collect()
}

/// The colours immediately before and after `t`. A single stop is continuous; coincident stops at
/// `t` yield the first and the last, so a hard colour step keeps both incident colours. At an
/// endpoint with no stop there, the gradient clamps to the nearest stop.
fn incident_colours(stops: &[(f64, [u8; 3])], t: f64) -> Option<([u8; 3], [u8; 3])> {
    let mut first = None;
    let mut last = None;
    for &(position, color) in stops {
        if (position.clamp(0.0, 1.0) - t).abs() <= 1e-9 {
            first.get_or_insert(color);
            last = Some(color);
        }
    }
    match (first, last) {
        (Some(left), Some(right)) => Some((left, right)),
        _ => {
            let (first_position, first_color) = *stops.first()?;
            let (last_position, last_color) = *stops.last()?;
            let first_position = first_position.clamp(0.0, 1.0);
            let last_position = last_position.clamp(0.0, 1.0);
            let color = if t <= first_position {
                first_color
            } else if t >= last_position {
                last_color
            } else {
                return None;
            };
            Some((color, color))
        }
    }
}

fn tessellate(rect: Rect, gradient: &GradientFill, stops: &[(f64, [u8; 3])], mirror_x: bool) -> Mesh {
    let mut mesh = Mesh::default();
    match gradient.kind {
        GradientKind::Linear { degree } => linear_mesh(&mut mesh, rect, stops, degree, mirror_x),
        GradientKind::Path { left, right, top, bottom } => {
            path_mesh(&mut mesh, rect, gradient, stops, (left.min(right), left.max(right)), (top.min(bottom), top.max(bottom)), mirror_x);
        }
    }
    mesh
}

/// Tessellates a linear gradient in the gradient's own rotated frame. Colour depends only on the
/// gradient position `t`, which is affine in cell coordinates; columns at every stop position
/// make the colour piecewise affine across each cell, so two rows along the perpendicular axis
/// reproduce the gradient exactly without a uniform subdivision.
fn linear_mesh(mesh: &mut Mesh, rect: Rect, stops: &[(f64, [u8; 3])], degree: f64, mirror_x: bool) {
    let angle = degree.to_radians();
    let (dx, dy) = (angle.cos(), angle.sin());
    let lo = dx.min(0.0) + dy.min(0.0);
    let hi = dx.max(0.0) + dy.max(0.0);
    let span = hi - lo;
    if span.is_nan() || span <= 0.0 {
        return;
    }
    // Position columns: both ends plus every stop transition inside the cell. A position where
    // coincident stops change colour gets two columns carrying the incident colours, so the step
    // survives instead of taking the left stop's colour across the rest of the cell.
    let mut ts = vec![0.0, 1.0];
    for &(position, _) in stops {
        ts.push(position.clamp(0.0, 1.0));
    }
    // A stop whose colour differs from an adjacent stop is a colour change worth a line; sampling
    // exactly at the stop returns its own colour on both sides, so compare neighbours instead.
    let changes: Vec<f64> = stops
        .iter()
        .enumerate()
        .filter(|(i, (_, colour))| {
            i.checked_sub(1).and_then(|p| stops.get(p)).is_some_and(|(_, prev)| *prev != *colour)
                || stops.get(i + 1).is_some_and(|(_, next)| *next != *colour)
        })
        .map(|(_, &(position, _))| position.clamp(0.0, 1.0))
        .collect();
    let ts = capped_lines_keeping(ts, &changes, MAX_LINEAR_COLUMNS);
    let mut columns = Vec::with_capacity(ts.len());
    for &t in &ts {
        let Some((left, right)) = incident_colours(stops, t) else { continue };
        columns.push((t, left));
        if right != left {
            columns.push((t, right));
        }
    }
    let columns = capped_columns(columns, MAX_LINEAR_COLUMNS);
    if columns.len() < 2 {
        return;
    }
    // Perpendicular coordinate `s = -u' * dy + v * dx` over the unit square's corners: the
    // bounding box of the rotated cell in (t, s) space.
    let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
    let s_of = |u: f64, v: f64| -u * dy + v * dx;
    let s_lo = corners.iter().map(|&(u, v)| s_of(u, v)).fold(f64::INFINITY, f64::min);
    let s_hi = corners.iter().map(|&(u, v)| s_of(u, v)).fold(f64::NEG_INFINITY, f64::max);
    if !(s_lo.is_finite() && s_hi.is_finite()) {
        return;
    }
    let cols = columns.len();
    mesh.vertices.reserve(cols * 2);
    for &(t, rgb) in &columns {
        let w = lo + t * span;
        let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        for sv in [s_lo, s_hi] {
            // Inverse rotation of `(w, s)` back into normalised sample coordinates `(u', v)`.
            let sample_u = dx * w - dy * sv;
            let v = dy * w + dx * sv;
            let u = if mirror_x { 1.0 - sample_u } else { sample_u };
            let pos = pos2(rect.left() + rect.width() * u as f32, rect.top() + rect.height() * v as f32);
            mesh.colored_vertex(pos, color);
        }
    }
    for x in 0..cols as u32 - 1 {
        let i = x * 2;
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
}

/// Tessellates a path gradient on an axis-aligned grid whose lines include the focus edges and
/// every stop crossing of each axis's ramp, so each stop contour lies on grid lines.
fn path_mesh(
    mesh: &mut Mesh,
    rect: Rect,
    gradient: &GradientFill,
    stops: &[(f64, [u8; 3])],
    (lo_u, hi_u): (f64, f64),
    (lo_v, hi_v): (f64, f64),
    mirror_x: bool,
) {
    // A step: two adjacent stops share a position but not their colour. Its contour needs a line
    // on each side of the vertex, or the mesh draws one colour at the vertex and transitions to
    // the next uniform line instead of stepping.
    let steps: Vec<f64> = stops.windows(2).filter(|w| (w[0].0 - w[1].0).abs() < 1e-12 && w[0].1 != w[1].1).map(|w| w[0].0).collect();
    let colour_changes: Vec<f64> = stops
        .iter()
        .enumerate()
        .filter(|(i, (_, colour))| {
            i.checked_sub(1).and_then(|p| stops.get(p)).is_some_and(|(_, prev)| *prev != *colour)
                || stops.get(i + 1).is_some_and(|(_, next)| *next != *colour)
        })
        .map(|(_, &(position, _))| position.clamp(0.0, 1.0))
        .collect();
    let split = 1e-5;
    let path_lines = |base: usize, lo: f64, hi: f64| -> Vec<f64> {
        let mut transitions = vec![0.0, 1.0, lo, hi];
        // Each retained contour is a group: a hard step keeps its two side samples with it, so a
        // tight cap can drop the whole step but can never keep one side without the other.
        let mut groups: Vec<Vec<f64>> = Vec::new();
        for &(position, _) in stops {
            let p = position.clamp(0.0, 1.0);
            if p > 0.0 && p < 1.0 {
                let left = lo - p * lo.max(1e-9);
                let right = hi + p * (1.0 - hi).max(1e-9);
                // `steps` is sorted (it comes from consecutive equal positions); binary search
                // keeps the per-stop work logarithmic, so a long imported stop list stays linear
                // overall before the mesh cap applies.
                let is_step = steps.binary_search_by(|s| s.partial_cmp(&position).unwrap_or(std::cmp::Ordering::Equal)).is_ok();
                let changes_colour = colour_changes.binary_search_by(|c| c.partial_cmp(&position).unwrap_or(std::cmp::Ordering::Equal)).is_ok();
                for t in [left, right] {
                    if t > 0.0 && t < 1.0 {
                        transitions.push(t);
                        // Only a contour that carries a colour change deserves budget priority;
                        // same-colour stops remain available to the even fill.
                        if is_step || changes_colour {
                            let mut retained = vec![t];
                            if is_step {
                                for side in [-split, split] {
                                    let near = t + side;
                                    if near > 0.0 && near < 1.0 {
                                        transitions.push(near);
                                        retained.push(near);
                                    }
                                }
                            }
                            groups.push(retained);
                        }
                    }
                }
            }
        }
        let uniform: Vec<f64> = (0..=base).map(|i| i as f64 / base as f64).collect();
        let mut lines = sorted_unique(uniform.into_iter().chain(transitions.iter().copied()).collect());
        if lines.len() > MAX_PATH_LINES {
            // Many stops: spend the budget on the transition lines, always keeping the contour
            // positions where the colour changes (and both ends).
            lines = capped_lines_keeping_groups(transitions, &groups, MAX_PATH_LINES);
        }
        lines
    };
    let us = path_lines(segments(rect.width()), lo_u, hi_u);
    let vs = path_lines(segments(rect.height()), lo_v, hi_v);
    let (cols, rows) = (us.len(), vs.len());
    mesh.vertices.reserve(cols * rows);
    for &v in &vs {
        for &sample_u in &us {
            let rgb = gradient.sample_resolved(stops, sample_u, v).unwrap_or([0, 0, 0]);
            let u = if mirror_x { 1.0 - sample_u } else { sample_u };
            let pos = pos2(rect.left() + rect.width() * u as f32, rect.top() + rect.height() * v as f32);
            mesh.colored_vertex(pos, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
        }
    }
    let row = cols as u32;
    let limit = MAX_PATH_LINES * MAX_PATH_LINES + MAX_PATH_FAN_VERTICES;
    for y in 0..rows as u32 - 1 {
        for x in 0..cols as u32 - 1 {
            let i = y * row + x;
            let c0 = mesh.vertices[i as usize].color;
            let c1 = mesh.vertices[(i + 1) as usize].color;
            let c2 = mesh.vertices[(i + row) as usize].color;
            let c3 = mesh.vertices[(i + row + 1) as usize].color;
            // A path ramp can bend inside a quad (the contour through a corner): the fixed
            // diagonal then joins two equal-colour corners and paints the whole tile that colour.
            // Give such a quad its true centre and fan four triangles around it, within the same
            // vertex budget; quads whose corners already agree keep the cheap diagonal.
            let bends = !(c0 == c1 && c1 == c2 && c2 == c3);
            if bends && mesh.vertices.len() < limit {
                let u_mid = (us[x as usize] + us[x as usize + 1]) * 0.5;
                let v_mid = (vs[y as usize] + vs[y as usize + 1]) * 0.5;
                let rgb = gradient.sample_resolved(stops, u_mid, v_mid).unwrap_or([0, 0, 0]);
                let u = if mirror_x { 1.0 - u_mid } else { u_mid };
                let pos = pos2(rect.left() + rect.width() * u as f32, rect.top() + rect.height() * v_mid as f32);
                let centre = mesh.vertices.len() as u32;
                mesh.colored_vertex(pos, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                for (a, b) in [(i, i + 1), (i + 1, i + row + 1), (i + row + 1, i + row), (i + row, i)] {
                    mesh.add_triangle(a, b, centre);
                }
            } else {
                mesh.add_triangle(i, i + 1, i + row);
                mesh.add_triangle(i + 1, i + row + 1, i + row);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::model::{Color, GradientStop};

    fn narrow_stops() -> Vec<GradientStop> {
        vec![
            GradientStop { position: 0.0, color: Color::Rgb(0xFFFFFF) },
            GradientStop { position: 0.51, color: Color::Rgb(0xFFFFFF) },
            GradientStop { position: 0.52, color: Color::Rgb(0x000000) },
            GradientStop { position: 0.53, color: Color::Rgb(0xFFFFFF) },
            GradientStop { position: 1.0, color: Color::Rgb(0xFFFFFF) },
        ]
    }

    #[test]
    fn narrow_linear_stops_survive_in_the_mesh() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1600.0, 800.0));
        for degree in [0.0, 45.0, 90.0, 180.0, 270.0] {
            let g = GradientFill::linear(degree, narrow_stops());
            let stops = g.resolved_stops(&th);
            let mesh = tessellate(rect, &g, &stops, false);
            assert!(mesh.vertices.iter().any(|v| v.color == Color32::BLACK), "degree {degree}: the narrow black band keeps a vertex");
            assert!(mesh.vertices.iter().any(|v| v.color == Color32::WHITE), "degree {degree}: the white stops keep vertices");
        }
    }

    #[test]
    fn narrow_path_stops_survive_in_the_mesh() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1600.0, 800.0));
        let g = GradientFill::path(0.5, 0.5, 0.5, 0.5, narrow_stops());
        let stops = g.resolved_stops(&th);
        let mesh = tessellate(rect, &g, &stops, false);
        assert!(mesh.vertices.iter().any(|v| v.color == Color32::BLACK), "the narrow path stop keeps a vertex");
    }

    #[test]
    fn tessellation_stays_bounded_with_many_stops() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1600.0, 800.0));
        // More stops than any model cap: the model keeps them, the mesh stays bounded here.
        let stops: Vec<GradientStop> = (0..2000).map(|i| GradientStop { position: i as f64 / 1999.0, color: Color::Rgb(0x010000 + i) }).collect();
        let linear = GradientFill::linear(30.0, stops.clone());
        let resolved = linear.resolved_stops(&th);
        let mesh = tessellate(rect, &linear, &resolved, false);
        assert!(mesh.vertices.len() <= MAX_LINEAR_COLUMNS * 2, "linear mesh stays bounded: {}", mesh.vertices.len());
        let path = GradientFill::path(0.5, 0.5, 0.5, 0.5, stops);
        let resolved = path.resolved_stops(&th);
        let mesh = tessellate(rect, &path, &resolved, false);
        assert!(mesh.vertices.len() <= MAX_PATH_LINES * MAX_PATH_LINES + MAX_PATH_FAN_VERTICES, "path mesh stays bounded: {}", mesh.vertices.len());
    }

    #[test]
    fn coincident_linear_stops_keep_both_incident_colours() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 50.0));
        let g = GradientFill::linear(
            0.0,
            vec![
                GradientStop { position: 0.0, color: Color::Rgb(0xFF0000) },
                GradientStop { position: 0.5, color: Color::Rgb(0xFF0000) },
                GradientStop { position: 0.5, color: Color::Rgb(0x0000FF) },
                GradientStop { position: 1.0, color: Color::Rgb(0x0000FF) },
            ],
        );
        let stops = g.resolved_stops(&th);
        let mesh = tessellate(rect, &g, &stops, false);
        let at = |x: f32| -> Vec<Color32> { mesh.vertices.iter().filter(|v| (v.pos.x - x).abs() < 0.01).map(|v| v.color).collect() };
        let centre = at(100.0);
        assert!(centre.contains(&Color32::from_rgb(255, 0, 0)), "the left side of the step is red: {centre:?}");
        assert!(centre.contains(&Color32::from_rgb(0, 0, 255)), "the right side of the step is blue: {centre:?}");
        let end = at(200.0);
        assert!(end.iter().all(|c| *c == Color32::from_rgb(0, 0, 255)), "the right half stays blue: {end:?}");
    }

    #[test]
    fn a_capped_linear_ramp_keeps_its_one_dark_stop() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 50.0));
        let stops: Vec<GradientStop> = (0..129)
            .map(|i| GradientStop { position: i as f64 / 128.0, color: if i == 65 { Color::Rgb(0x000000) } else { Color::Rgb(0xFFFFFF) } })
            .collect();
        let g = GradientFill::linear(0.0, stops);
        let resolved = g.resolved_stops(&th);
        let mesh = tessellate(rect, &g, &resolved, false);
        assert!(mesh.vertices.iter().any(|v| v.color == Color32::BLACK), "the one black stop survives the column cap");
    }

    #[test]
    fn a_corner_path_tile_samples_its_true_centre() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(16.0, 16.0));
        let g = GradientFill::path(
            0.5,
            0.5,
            0.5,
            0.5,
            vec![GradientStop { position: 0.0, color: Color::Rgb(0x000000) }, GradientStop { position: 1.0, color: Color::Rgb(0xFFFFFF) }],
        );
        let stops = g.resolved_stops(&th);
        let mesh = tessellate(rect, &g, &stops, false);
        let index = mesh
            .vertices
            .iter()
            .position(|v| (v.pos.x - 4.0).abs() < 0.01 && (v.pos.y - 4.0).abs() < 0.01)
            .expect("the upper-left tile's centre vertex");
        let expected = g.sample_resolved(&stops, 0.25, 0.25).expect("a sampled centre colour");
        assert_eq!(
            mesh.vertices[index].color,
            Color32::from_rgb(expected[0], expected[1], expected[2]),
            "the centre vertex carries the sampled mid-grey"
        );
        assert!(mesh.indices.chunks(3).any(|tri| tri.contains(&(index as u32))), "the fan's triangles reference the centre vertex");
    }

    #[test]
    fn coincident_path_stops_keep_both_incident_colours() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1600.0, 800.0));
        let g = GradientFill::path(
            0.5,
            0.5,
            0.5,
            0.5,
            vec![
                GradientStop { position: 0.0, color: Color::Rgb(0xFF0000) },
                GradientStop { position: 0.5, color: Color::Rgb(0xFF0000) },
                GradientStop { position: 0.5, color: Color::Rgb(0x0000FF) },
                GradientStop { position: 1.0, color: Color::Rgb(0x0000FF) },
            ],
        );
        let stops = g.resolved_stops(&th);
        let mesh = tessellate(rect, &g, &stops, false);
        // The contour sits at u = 0.75 (x = 1200) on v = 0.5 (y = 400): both incident colours
        // must be present within a pixel of it, not a 100 px transition.
        let near: Vec<Color32> =
            mesh.vertices.iter().filter(|v| (v.pos.x - 1200.0).abs() < 1.0 && (v.pos.y - 400.0).abs() < 1.0).map(|v| v.color).collect();
        assert!(near.contains(&Color32::from_rgb(255, 0, 0)), "the inside of the step is red: {near:?}");
        assert!(near.contains(&Color32::from_rgb(0, 0, 255)), "the outside of the step is blue: {near:?}");
    }

    #[test]
    fn mirroring_reverses_the_gradient_colours() {
        let th = Theme::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 50.0));
        let g = GradientFill::linear(
            0.0,
            vec![GradientStop { position: 0.0, color: Color::Rgb(0xFF0000) }, GradientStop { position: 1.0, color: Color::Rgb(0x0000FF) }],
        );
        let stops = g.resolved_stops(&th);
        let at = |mirror: bool, x: f32| -> Color32 {
            let mesh = tessellate(rect, &g, &stops, mirror);
            mesh.vertices.iter().filter(|v| (v.pos.x - x).abs() < 0.01).min_by(|a, b| a.pos.y.total_cmp(&b.pos.y)).expect("vertex at the edge").color
        };
        assert_eq!(at(false, 0.0), Color32::from_rgb(255, 0, 0));
        assert_eq!(at(false, 200.0), Color32::from_rgb(0, 0, 255));
        assert_eq!(at(true, 0.0), Color32::from_rgb(0, 0, 255));
        assert_eq!(at(true, 200.0), Color32::from_rgb(255, 0, 0));
    }
}
