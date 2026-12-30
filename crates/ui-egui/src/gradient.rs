//! Painting a cell gradient with egui's mesh painter.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Color32, Mesh, Painter, Rect, pos2};
use gridcraft_engine::model::{GradientFill, GradientKind, SharedGradient, Theme};

/// Cap on linear-gradient columns (one per stop transition). A hostile gradient with more stops
/// than this is subsampled evenly, keeping every cell's mesh bounded.
const MAX_LINEAR_COLUMNS: usize = 65;
/// Cap on lines per axis of a path-gradient grid (base samples plus stop-transition lines).
/// Bounds the mesh grid at `MAX_PATH_LINES * MAX_PATH_LINES` vertices per cell.
const MAX_PATH_LINES: usize = 33;
/// Extra vertices the fan centres may add on top of the grid, kept as a separate budget so a
/// saturated grid still gets its bent quads sampled.
const MAX_PATH_FAN_VERTICES: usize = MAX_PATH_LINES * MAX_PATH_LINES / 2;
/// Most gradient plans kept in one UI context, and their approximate stop memory.
const MAX_PLANS: usize = 16;
const MAX_PLAN_BYTES: usize = 8 << 20;
/// Most path-grid templates cached per gradient for the base sizes actually drawn.
const MAX_PATH_TEMPLATES: usize = 8;

/// A gradient's resolved stops and tessellation inputs, reused by every cell that paints it.
struct Plan {
    stops: Arc<[(f64, [u8; 3])]>,
    linear_columns: Option<Vec<(f64, [u8; 3])>>,
    path: Option<PathPlan>,
}

type PathLines = HashMap<(u8, u8), Arc<[f64]>>;
type PathTemplates = HashMap<(u8, u8), Arc<PathTemplate>>;

struct PathPlan {
    steps: Vec<f64>,
    changes: Vec<f64>,
    focus_u: (f64, f64),
    focus_v: (f64, f64),
    lines: Mutex<PathLines>,
    templates: Mutex<PathTemplates>,
}

/// A path gradient's vertices and triangles for one pair of grid subdivisions, in normalized cell
/// coordinates and sampled colours: a cell only scales the coordinates to its rect.
struct PathTemplate {
    verts: Vec<(f64, f64, [u8; 3])>,
    indices: Vec<u32>,
}

#[derive(Default)]
struct PlanCache {
    entries: HashMap<SharedGradient, PlanEntry>,
    bytes: usize,
}

struct PlanEntry {
    theme: Theme,
    plan: Arc<Plan>,
    bytes: usize,
    used: u64,
}

impl Plan {
    fn new(gradient: &GradientFill, stops: Arc<[(f64, [u8; 3])]>) -> Plan {
        let linear_columns = match gradient.kind {
            GradientKind::Linear { .. } => Some(linear_columns(&stops)),
            GradientKind::Path { .. } => None,
        };
        let path = match gradient.kind {
            GradientKind::Path { left, right, top, bottom } => {
                Some(PathPlan::new(&stops, (left.min(right), left.max(right)), (top.min(bottom), top.max(bottom))))
            }
            GradientKind::Linear { .. } => None,
        };
        Plan { stops, linear_columns, path }
    }

    fn bytes(&self) -> usize {
        let stops = self.stops.len().saturating_mul(std::mem::size_of::<(f64, [u8; 3])>());
        let columns = self.linear_columns.as_ref().map_or(0, |c| c.len().saturating_mul(std::mem::size_of::<(f64, [u8; 3])>()));
        let lines = self.path.as_ref().map_or(0, |p| (p.steps.len() + p.changes.len()).saturating_mul(std::mem::size_of::<f64>()) + 256);
        stops.saturating_add(columns).saturating_add(lines)
    }
}

impl PathPlan {
    fn new(stops: &[(f64, [u8; 3])], focus_u: (f64, f64), focus_v: (f64, f64)) -> PathPlan {
        let steps: Vec<f64> = stops.windows(2).filter(|w| (w[0].0 - w[1].0).abs() < 1e-12 && w[0].1 != w[1].1).map(|w| w[0].0).collect();
        let changes: Vec<f64> = stops
            .iter()
            .enumerate()
            .filter(|(i, (_, colour))| {
                i.checked_sub(1).and_then(|p| stops.get(p)).is_some_and(|(_, prev)| *prev != *colour)
                    || stops.get(i + 1).is_some_and(|(_, next)| *next != *colour)
            })
            .map(|(_, &(position, _))| position.clamp(0.0, 1.0))
            .collect();
        PathPlan { steps, changes, focus_u, focus_v, lines: Mutex::new(HashMap::new()), templates: Mutex::new(HashMap::new()) }
    }

    fn lines(&self, axis: u8, base: usize, stops: &[(f64, [u8; 3])]) -> Arc<[f64]> {
        let key = (axis, base as u8);
        if let Some(lines) = self.lines.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return lines.clone();
        }
        let (lo, hi) = if axis == 0 { self.focus_u } else { self.focus_v };
        let built: Arc<[f64]> = path_lines(base, lo, hi, stops, &self.steps, &self.changes).into();
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).insert(key, built.clone());
        built
    }

    fn template(&self, gradient: &GradientFill, stops: &[(f64, [u8; 3])], base_u: u8, base_v: u8) -> Arc<PathTemplate> {
        let key = (base_u, base_v);
        if let Some(template) = self.templates.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return template.clone();
        }
        let us = self.lines(0, usize::from(base_u), stops);
        let vs = self.lines(1, usize::from(base_v), stops);
        let built = Arc::new(PathTemplate::build(gradient, stops, &us, &vs));
        let mut templates = self.templates.lock().unwrap_or_else(PoisonError::into_inner);
        if templates.len() >= MAX_PATH_TEMPLATES {
            templates.clear();
        }
        templates.insert(key, built.clone());
        built
    }
}

impl PathTemplate {
    fn build(gradient: &GradientFill, stops: &[(f64, [u8; 3])], us: &[f64], vs: &[f64]) -> PathTemplate {
        let (cols, rows) = (us.len(), vs.len());
        if cols < 2 || rows < 2 {
            return PathTemplate { verts: Vec::new(), indices: Vec::new() };
        }
        let mut verts = Vec::with_capacity(cols * rows);
        for &v in vs {
            for &sample_u in us {
                let rgb = gradient.sample_resolved(stops, sample_u, v).unwrap_or([0, 0, 0]);
                verts.push((sample_u, v, rgb));
            }
        }
        let mut indices = Vec::new();
        let row = cols as u32;
        let limit = MAX_PATH_LINES * MAX_PATH_LINES + MAX_PATH_FAN_VERTICES;
        for y in 0..rows as u32 - 1 {
            for x in 0..cols as u32 - 1 {
                let i = y * row + x;
                let c0 = verts[i as usize].2;
                let c1 = verts[(i + 1) as usize].2;
                let c2 = verts[(i + row) as usize].2;
                let c3 = verts[(i + row + 1) as usize].2;
                let bends = !(c0 == c1 && c1 == c2 && c2 == c3);
                if bends && verts.len() < limit {
                    let u_mid = (us[x as usize] + us[x as usize + 1]) * 0.5;
                    let v_mid = (vs[y as usize] + vs[y as usize + 1]) * 0.5;
                    let rgb = gradient.sample_resolved(stops, u_mid, v_mid).unwrap_or([0, 0, 0]);
                    let centre = verts.len() as u32;
                    verts.push((u_mid, v_mid, rgb));
                    indices.extend_from_slice(&[i, i + 1, centre, i + 1, i + row + 1, centre, i + row + 1, i + row, centre, i + row, i, centre]);
                } else {
                    indices.extend_from_slice(&[i, i + 1, i + row, i + 1, i + row + 1, i + row]);
                }
            }
        }
        PathTemplate { verts, indices }
    }
}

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
    let plan = Plan::new(gradient, stops.into());
    paint_plan(painter, rect, gradient, &plan, mirror_x);
}

/// Paints a gradient shared by many cells, reusing one resolved-stop/tessellation plan per
/// gradient handle and theme instead of resolving and preprocessing its stops for every cell.
pub(crate) fn paint_gradient(painter: &Painter, rect: Rect, gradient: &SharedGradient, theme: &Theme, mirror_x: bool) {
    if !(rect.is_finite() && rect.is_positive()) || gradient.stops.is_empty() {
        return;
    }
    let plan = cached_plan(painter.ctx(), gradient, theme);
    paint_plan(painter, rect, gradient, &plan, mirror_x);
}

fn paint_plan(painter: &Painter, rect: Rect, gradient: &GradientFill, plan: &Plan, mirror_x: bool) {
    let mesh = mesh_from_plan(rect, gradient, plan, mirror_x);
    if mesh.indices.is_empty() {
        return;
    }
    // Linear tessellation extends the grid outside `rect` (its rotated bounding box): clip it.
    painter.with_clip_rect(rect).add(mesh);
}

fn cached_plan(ctx: &egui::Context, gradient: &SharedGradient, theme: &Theme) -> Arc<Plan> {
    let cache = ctx.data_mut(|data| data.get_temp_mut_or_default::<Arc<Mutex<PlanCache>>>(egui::Id::unique("gridcraft.gradient_plans")).clone());
    let frame = ctx.cumulative_frame_nr();
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = guard.entries.get_mut(gradient)
        && entry.theme == *theme
    {
        entry.used = frame;
        return entry.plan.clone();
    }
    // Estimate the new plan from its stop count and evict before resolving and building it, so
    // cache pressure cannot rebuild a plan only to evict it again in the same paint pass.
    let estimate = if gradient.is_linear() {
        gradient.stops.len().saturating_mul(std::mem::size_of::<(f64, [u8; 3])>())
    } else {
        gradient.stops.len().saturating_mul(std::mem::size_of::<(f64, [u8; 3])>() + 2 * std::mem::size_of::<f64>()).saturating_add(4096)
    };
    if let Some(previous) = guard.entries.remove(gradient) {
        guard.bytes = guard.bytes.saturating_sub(previous.bytes);
    }
    guard.entries.retain(|_, entry| entry.used.saturating_add(120) >= frame);
    guard.bytes = guard.entries.values().map(|entry| entry.bytes).sum();
    while !guard.entries.is_empty() && (guard.entries.len() >= MAX_PLANS || guard.bytes.saturating_add(estimate) > MAX_PLAN_BYTES) {
        let Some(oldest) = guard.entries.iter().min_by_key(|(_, entry)| entry.used).map(|(key, _)| key.clone()) else {
            break;
        };
        if let Some(removed) = guard.entries.remove(&oldest) {
            guard.bytes = guard.bytes.saturating_sub(removed.bytes);
        }
    }
    let stops: Arc<[(f64, [u8; 3])]> = gradient.resolved_stops(theme).into();
    let plan = Arc::new(Plan::new(gradient, stops));
    let bytes = plan.bytes();
    guard.entries.insert(gradient.clone(), PlanEntry { theme: theme.clone(), plan: plan.clone(), bytes, used: frame });
    guard.bytes = guard.bytes.saturating_add(bytes);
    plan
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
    // Both `lines` and `keep` are position-sorted: walk them once instead of scanning every
    // colour-change position for each retained line (quadratic on a long imported stop list).
    let mut middle: Vec<f64> = Vec::new();
    let mut keep_at = 0usize;
    for &t in &lines {
        if !(t > 0.0 && t < 1.0) {
            continue;
        }
        while keep_at < keep.len() && keep[keep_at] < t - 1e-12 {
            keep_at += 1;
        }
        if keep_at < keep.len() && (keep[keep_at] - t).abs() <= 1e-12 {
            middle.push(t);
        }
    }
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
    if stops.is_empty() {
        return None;
    }
    // `stops` is position-sorted; the coincident range is found in O(log n), not by scanning a
    // long imported stop list once for every retained column.
    let lo = stops.partition_point(|&(position, _)| position.clamp(0.0, 1.0) < t - 1e-9);
    let hi = stops.partition_point(|&(position, _)| position.clamp(0.0, 1.0) <= t + 1e-9);
    if lo < hi {
        return Some((stops[lo].1, stops[hi - 1].1));
    }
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

#[cfg(test)]
fn tessellate(rect: Rect, gradient: &GradientFill, stops: &[(f64, [u8; 3])], mirror_x: bool) -> Mesh {
    let plan = Plan::new(gradient, stops.to_vec().into());
    mesh_from_plan(rect, gradient, &plan, mirror_x)
}

fn mesh_from_plan(rect: Rect, gradient: &GradientFill, plan: &Plan, mirror_x: bool) -> Mesh {
    let mut mesh = Mesh::default();
    match gradient.kind {
        GradientKind::Linear { degree } => {
            if let Some(columns) = &plan.linear_columns {
                linear_mesh(&mut mesh, rect, columns, degree, mirror_x);
            }
        }
        GradientKind::Path { .. } => {
            let Some(path) = &plan.path else { return mesh };
            let base_u = segments(rect.width()) as u8;
            let base_v = segments(rect.height()) as u8;
            let template = path.template(gradient, &plan.stops, base_u, base_v);
            mesh.vertices.reserve(template.verts.len());
            for &(sample_u, v, rgb) in &template.verts {
                let u = if mirror_x { 1.0 - sample_u } else { sample_u };
                let pos = pos2(rect.left() + rect.width() * u as f32, rect.top() + rect.height() * v as f32);
                mesh.colored_vertex(pos, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            }
            mesh.indices.extend_from_slice(&template.indices);
        }
    }
    mesh
}

/// Position columns of a linear gradient: both ends plus every stop transition inside the cell,
/// bounded to twice the column cap. A position where coincident stops change colour gets two
/// columns carrying the incident colours, so the step survives instead of taking the left stop's
/// colour across the rest of the cell. Built once per gradient handle, not once per painted cell.
fn linear_columns(stops: &[(f64, [u8; 3])]) -> Vec<(f64, [u8; 3])> {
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
    capped_columns(columns, MAX_LINEAR_COLUMNS)
}

/// Tessellates a linear gradient in the gradient's own rotated frame. Colour depends only on the
/// gradient position `t`, which is affine in cell coordinates; columns at every stop position
/// make the colour piecewise affine across each cell, so two rows along the perpendicular axis
/// reproduce the gradient exactly without a uniform subdivision.
fn linear_mesh(mesh: &mut Mesh, rect: Rect, columns: &[(f64, [u8; 3])], degree: f64, mirror_x: bool) {
    let angle = degree.to_radians();
    let (dx, dy) = (angle.cos(), angle.sin());
    let lo = dx.min(0.0) + dy.min(0.0);
    let hi = dx.max(0.0) + dy.max(0.0);
    let span = hi - lo;
    if span.is_nan() || span <= 0.0 || columns.len() < 2 {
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
    for &(t, rgb) in columns {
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

/// The lines of a path gradient on one axis: the uniform grid plus the focus edges and every stop
/// crossing of the ramp, capped with colour-change contours prioritized by group.
fn path_lines(base: usize, lo: f64, hi: f64, stops: &[(f64, [u8; 3])], steps: &[f64], colour_changes: &[f64]) -> Vec<f64> {
    let split = 1e-5;
    let mut transitions = vec![0.0, 1.0, lo, hi];
    // Each retained contour is a group: a hard step keeps its two side samples with it, so a
    // tight cap can drop the whole step but can never keep one side without the other.
    let mut groups: Vec<Vec<f64>> = Vec::new();
    for &(position, _) in stops {
        let p = position.clamp(0.0, 1.0);
        if p > 0.0 && p < 1.0 {
            let left = lo - p * lo.max(1e-9);
            let right = hi + p * (1.0 - hi).max(1e-9);
            // `steps` is sorted (it comes from consecutive equal positions); binary search keeps
            // the per-stop work logarithmic, so a long imported stop list stays linear overall
            // before the mesh cap applies.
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
    fn a_gradient_plan_is_shared_between_cells() {
        let ctx = egui::Context::default();
        let th = Theme::default();
        let stops: Vec<GradientStop> = (0..2000).map(|i| GradientStop { position: i as f64 / 1999.0, color: Color::Rgb(0x010000 + i) }).collect();
        let g = SharedGradient::from(GradientFill::linear(30.0, stops));
        let a = cached_plan(&ctx, &g, &th);
        let b = cached_plan(&ctx, &g, &th);
        assert!(Arc::ptr_eq(&a, &b), "the second cell reuses the gradient's resolved stops and columns");
        assert_eq!(a.stops.len(), 2000);
        assert!(a.linear_columns.as_ref().is_some_and(|columns| columns.len() <= MAX_LINEAR_COLUMNS * 2));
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
