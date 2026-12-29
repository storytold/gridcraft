use super::effects;
use super::fill;
use super::frame::Bx;
use super::points;
use super::trend::clip_unit;
use super::{Ctx, DARK_TEXT, MAX_LINE_PTS, MAX_MARKERS, PI, Prim, Rgba, WHITE};
use crate::Chart;
use gridcraft_model::{ChartEffects, ChartGradient};
use std::collections::HashSet;

/// One marker allowance shared by the base and point-override passes. Slots for explicit marker
/// overrides are reserved so the base pass cannot spend them first.
pub(super) struct MarkerBudget {
    used: usize,
    reserved: usize,
}

/// The styling shared by the regular and point-override marker passes.
#[derive(Clone, Copy)]
pub(super) struct MarkerStyle {
    pub r: f32,
    pub color: Rgba,
    pub plot: Option<Bx>,
}

impl MarkerStyle {
    fn contains(self, p: [f32; 2]) -> bool {
        self.plot.is_none_or(|b| inside_plot(p, b))
    }
}

/// The fill and effect inputs of one area run.
#[derive(Clone, Copy)]
pub(super) struct AreaStyle<'a> {
    pub cw: f32,
    pub color: Rgba,
    pub fill: Rgba,
    pub stroke: Option<(Rgba, f32)>,
    pub gradient: Option<&'a ChartGradient>,
    pub fx: Option<&'a ChartEffects>,
}

impl MarkerBudget {
    pub(super) fn new(chart: &Chart, si: usize, pts: &[Option<[f32; 2]>], plot: Option<Bx>) -> Self {
        let inside = |p: &[f32; 2]| plot.is_none_or(|b| inside_plot(*p, b));
        let reserved = pts.iter().enumerate().filter(|(j, p)| p.as_ref().is_some_and(inside) && points::draws_marker_override(chart, si, *j)).count();
        Self { used: 0, reserved }
    }

    fn base_limit(&self) -> usize {
        MAX_MARKERS.saturating_sub(self.reserved)
    }

    fn spend(&mut self) -> bool {
        if self.used >= MAX_MARKERS {
            return false;
        }
        self.used += 1;
        true
    }
}

// ---------------------------------------------------------------- helpers

/// Reduces a long polyline to first/min/max/last per pixel column.
pub(super) fn decimate(pts: Vec<[f32; 2]>, max: usize) -> Vec<[f32; 2]> {
    if pts.len() <= max {
        return pts;
    }
    let mut out = Vec::with_capacity(max * 2);
    let mut i = 0;
    while let Some(p) = pts.get(i) {
        let col = p[0].floor();
        let (start, mut mn, mut mx) = (i, i, i);
        let mut k = i + 1;
        while let Some(q) = pts.get(k) {
            if q[0].floor() != col {
                break;
            }
            if pts.get(mn).is_some_and(|m| q[1] < m[1]) {
                mn = k;
            }
            if pts.get(mx).is_some_and(|m| q[1] > m[1]) {
                mx = k;
            }
            k += 1;
        }
        let mut idx = [start, mn, mx, k - 1];
        idx.sort_unstable();
        let mut last = usize::MAX;
        for ix in idx {
            if ix != last
                && let Some(q) = pts.get(ix)
            {
                out.push(*q);
                last = ix;
            }
        }
        i = k;
    }
    if out.len() > max * 4 {
        let step = out.len() / (max * 2) + 1;
        let last = out.last().copied();
        let mut s: Vec<[f32; 2]> = out.into_iter().step_by(step).collect();
        if let Some(l) = last
            && s.last() != Some(&l)
        {
            s.push(l);
        }
        return s;
    }
    out
}

/// Decimates the top and baseline of an area chart together at the same horizontal indices so
/// `area_mesh`'s paired vertical-strip topology (`pts[i]` ↔ `pts[2n - 1 - i]`) is preserved.
pub(super) fn decimate_area(top: Vec<[f32; 2]>, base: Vec<[f32; 2]>, max: usize) -> Vec<[f32; 2]> {
    let n = top.len().min(base.len());
    if n == 0 {
        return Vec::new();
    }
    if n <= max {
        let mut poly = top;
        poly.truncate(n);
        poly.extend(base.into_iter().take(n).rev());
        return poly;
    }
    let mut cols: Vec<[usize; 6]> = Vec::new();
    let mut keep = Vec::with_capacity(max * 2);
    let mut i = 0;
    while i < n {
        let col = top[i][0].floor();
        let (start, mut t_mn, mut t_mx, mut b_mn, mut b_mx) = (i, i, i, i, i);
        let mut k = i + 1;
        while k < n && top[k][0].floor() == col {
            if top[k][1] < top[t_mn][1] {
                t_mn = k;
            }
            if top[k][1] > top[t_mx][1] {
                t_mx = k;
            }
            if base[k][1] < base[b_mn][1] {
                b_mn = k;
            }
            if base[k][1] > base[b_mx][1] {
                b_mx = k;
            }
            k += 1;
        }
        let entry = [start, t_mn, t_mx, b_mn, b_mx, k - 1];
        cols.push(entry);
        let mut idx = entry;
        idx.sort_unstable();
        let mut last = usize::MAX;
        for ix in idx {
            if ix != last {
                keep.push(ix);
                last = ix;
            }
        }
        i = k;
    }
    if keep.len() > max * 4 {
        let max_groups = (max * 4 / 6).max(1);
        let group_size = cols.len().div_ceil(max_groups);
        keep.clear();
        for ch in cols.chunks(group_size) {
            let start = ch[0][0];
            let end = ch.last().map_or(start, |c| c[5]);
            let t_mn = ch.iter().map(|c| c[1]).min_by(|&a, &b| top[a][1].total_cmp(&top[b][1])).unwrap_or(start);
            let t_mx = ch.iter().map(|c| c[2]).max_by(|&a, &b| top[a][1].total_cmp(&top[b][1])).unwrap_or(start);
            let b_mn = ch.iter().map(|c| c[3]).min_by(|&a, &b| base[a][1].total_cmp(&base[b][1])).unwrap_or(start);
            let b_mx = ch.iter().map(|c| c[4]).max_by(|&a, &b| base[a][1].total_cmp(&base[b][1])).unwrap_or(start);
            let mut idx = [start, t_mn, t_mx, b_mn, b_mx, end];
            idx.sort_unstable();
            let mut last = usize::MAX;
            for ix in idx {
                if ix != last {
                    keep.push(ix);
                    last = ix;
                }
            }
        }
    }
    let mut poly = Vec::with_capacity(keep.len() * 2);
    for &ix in &keep {
        poly.push(top[ix]);
    }
    for &ix in keep.iter().rev() {
        poly.push(base[ix]);
    }
    poly
}

/// Draws a polyline split at gaps (`None`), decimated when long. With `smooth` (the plot box),
/// each run is interpolated with a Catmull-Rom spline so the line curves through the data points.
///
/// The points of the smoothed runs (data points included) are budgeted across all the runs of the line, not per run:
/// short runs between gaps escape decimation, and 100 sub-segments each would turn a
/// 100,000-point series of three-point runs into millions of points. Past the budget the
/// remaining runs are drawn through their data points only.
pub(super) fn draw_runs(ctx: &mut Ctx, pts: &[Option<[f32; 2]>], color: Rgba, width: f32, smooth: Option<Bx>) {
    let mut budget = MAX_LINE_PTS * 2;
    let mut run: Vec<[f32; 2]> = Vec::new();
    for p in pts.iter().chain(std::iter::once(&None)) {
        match p {
            Some(p) => run.push(*p),
            None => {
                if run.len() >= 2 {
                    let r = decimate(std::mem::take(&mut run), MAX_LINE_PTS);
                    let r = match smooth {
                        Some(plot) => {
                            let r = smooth_run(r, plot, budget);
                            budget = budget.saturating_sub(r.len());
                            r
                        }
                        None => r,
                    };
                    ctx.line(r, color, width);
                } else {
                    run.clear();
                }
            }
        }
    }
}

/// Catmull-Rom spline through `pts`: every segment gets the same number of sub-segments (up to
/// 100), chosen so the whole curve stays within `cap` points (one per data point when `cap` is
/// smaller than that). Endpoints are
/// duplicated so the curve passes through the first and last points, and the curve is clamped
/// to the `plot` box (a spline overshoots its data near sharp turns).
fn smooth_run(pts: Vec<[f32; 2]>, plot: Bx, cap: usize) -> Vec<[f32; 2]> {
    let n = pts.len();
    if n < 3 {
        return pts;
    }
    let steps = (cap / n).clamp(1, 100);
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(n.saturating_mul(steps).min(cap) + 1);
    let at = |i: isize| -> [f32; 2] {
        let j = i.clamp(0, n as isize - 1) as usize;
        pts.get(j).copied().unwrap_or([0.0, 0.0])
    };
    let (x0, x1) = (plot.x.min(plot.right()), plot.x.max(plot.right()));
    let (y0, y1) = (plot.y.min(plot.bottom()), plot.y.max(plot.bottom()));
    let clip = |p: [f32; 2]| [p[0].clamp(x0, x1), p[1].clamp(y0, y1)];
    for i in 0..n.saturating_sub(1) {
        let (p0, p1, p2, p3) = (at(i as isize - 1), at(i as isize), at(i as isize + 1), at(i as isize + 2));
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            out.push(clip(catmull(p0, p1, p2, p3, t)));
        }
    }
    out.push(clip(at(n as isize - 1)));
    out
}

/// One Catmull-Rom point between `p1` and `p2` (uniform parameterisation), tangent-scaled by 0.5.
fn catmull(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let t2 = t * t;
    let t3 = t2 * t;
    let mut o = [0.0f32; 2];
    for k in 0..2 {
        let (a0, a1, a2, a3) = (p0[k], p1[k], p2[k], p3[k]);
        o[k] = 0.5 * ((2.0 * a1) + (-a0 + a2) * t + (2.0 * a0 - 5.0 * a1 + 4.0 * a2 - a3) * t2 + (-a0 + 3.0 * a1 - 3.0 * a2 + a3) * t3);
    }
    o
}

pub(super) fn draw_markers(ctx: &mut Ctx, pts: impl Iterator<Item = [f32; 2]>, r: f32, color: Rgba, limit: usize) {
    let mut seen = HashSet::new();
    for p in pts {
        if seen.len() >= limit {
            break;
        }
        if seen.insert(((p[0] * 0.5) as i32, (p[1] * 0.5) as i32)) {
            ctx.out.push(Prim::Circle { cx: p[0], cy: p[1], r, fill: Some(color), stroke: Some((WHITE, 0.75)) });
        }
    }
}

/// Whether a marker lies within the inclusive plot bounds.
pub(super) fn inside_plot(p: [f32; 2], plot: Bx) -> bool {
    p[0] >= plot.x && p[0] <= plot.right() && p[1] >= plot.y && p[1] <= plot.bottom()
}

/// The series' regular markers, leaving out points whose own format replaces or hides theirs
/// (those are drawn after [`style_series`] so the series style cannot overwrite them).
pub(super) fn draw_base_markers(ctx: &mut Ctx, chart: &Chart, si: usize, pts: &[Option<[f32; 2]>], style: MarkerStyle, budget: &MarkerBudget) {
    if !points::has_overrides(chart, si) {
        let it = pts.iter().flatten().copied();
        match style.plot {
            Some(b) => draw_markers(ctx, it.filter(|p| inside_plot(*p, b)), style.r, style.color, budget.base_limit()),
            None => draw_markers(ctx, it, style.r, style.color, budget.base_limit()),
        }
        return;
    }
    let mut seen = HashSet::new();
    for (j, p) in pts.iter().enumerate() {
        let Some(p) = p else { continue };
        if !style.contains(*p) || points::hides_marker(chart, si, j) || points::replaces_marker(chart, si, j) {
            continue;
        }
        if seen.len() >= budget.base_limit() {
            break;
        }
        if seen.insert(((p[0] * 0.5) as i32, (p[1] * 0.5) as i32)) {
            ctx.out.push(Prim::Circle { cx: p[0], cy: p[1], r: style.r, fill: Some(style.color), stroke: Some((WHITE, 0.75)) });
        }
    }
}

/// Markers a point's own format asks for, drawn over the series-styled line and markers.
pub(super) fn draw_point_markers(ctx: &mut Ctx, chart: &Chart, si: usize, pts: &[Option<[f32; 2]>], style: MarkerStyle, budget: &mut MarkerBudget) {
    if !points::has_overrides(chart, si) {
        return;
    }
    for (j, p) in pts.iter().enumerate() {
        let Some(p) = p else { continue };
        if !style.contains(*p) {
            continue;
        }
        if let Some(m) = points::mark(chart, si, j, style.r, style.color)
            && budget.spend()
        {
            points::draw_mark(ctx, *p, &m);
        }
    }
}

/// Recolours the original line segments that end at points with a line-colour override. The
/// segment keeps its width and dash: no solid stroke is painted over the dashed one (which would
/// show the original colour through a translucent override).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_point_segments(
    ctx: &mut Ctx,
    chart: &Chart,
    si: usize,
    pts: &[Option<[f32; 2]>],
    series_color: Rgba,
    width: f32,
    plot: Option<Bx>,
    from: usize,
) {
    if !points::has_overrides(chart, si) {
        return;
    }
    let dash = chart.format.series.get(&si).is_some_and(|s| s.dashed);
    for (j, p) in pts.iter().enumerate().skip(1) {
        let point_width = points::line_width(chart, si, j);
        let Some(color) = points::line_color(chart, si, j).or_else(|| point_width.map(|_| series_color)) else { continue };
        let width = point_width.unwrap_or(width);
        let (Some(a), Some(b)) = (pts.get(j - 1).copied().flatten(), p.as_ref().copied()) else { continue };
        // Clip the segment to the plot first: a point override on an endpoint outside the plot
        // still applies to the visible part of the segment, which is what the base run painted.
        let (va, vb) = match plot {
            Some(bx) => {
                let ua = ((f64::from(a[0]) - f64::from(bx.x)) / f64::from(bx.w), (f64::from(a[1]) - f64::from(bx.y)) / f64::from(bx.h));
                let ub = ((f64::from(b[0]) - f64::from(bx.x)) / f64::from(bx.w), (f64::from(b[1]) - f64::from(bx.y)) / f64::from(bx.h));
                let Some(((ua0, ua1), (ub0, ub1), _, _)) = super::trend::clip_segment(ua, ub) else { continue };
                ([bx.x + ua0 as f32 * bx.w, bx.y + ua1 as f32 * bx.h], [bx.x + ub0 as f32 * bx.w, bx.y + ub1 as f32 * bx.h])
            }
            None => (a, b),
        };
        let same = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).abs() < 0.01 && (p[1] - q[1]).abs() < 0.01;
        // Repeated edges (scatter `A, B, A`) need the occurrence that belongs to this source
        // segment, not the first equal pair in the emitted primitives.
        let occurrence = (1..j)
            .filter(|&k| {
                pts.get(k - 1)
                    .copied()
                    .flatten()
                    .zip(pts.get(k).copied().flatten())
                    .is_some_and(|(p, q)| (same(p, a) && same(q, b)) || (same(p, b) && same(q, a)))
            })
            .count();
        let mut wanted = occurrence;
        let mut fallback: Option<(usize, usize)> = None;
        let mut replaced = false;
        let mut idx = from;
        while idx < ctx.out.len() {
            let (line_pts, original, line_width, line_dash) = match &ctx.out[idx] {
                Prim::Line { pts, color, width, dash } => (pts.clone(), *color, *width, *dash),
                _ => {
                    idx += 1;
                    continue;
                }
            };
            let matches: Vec<usize> = line_pts
                .windows(2)
                .enumerate()
                .filter(|(_, w)| (same(w[0], va) && same(w[1], vb)) || (same(w[0], vb) && same(w[1], va)))
                .map(|(k, _)| k)
                .collect();
            let Some(&k) = matches.get(wanted) else {
                // Remember the last surviving occurrence in any primitive; it is used only after
                // the complete search, so an earlier repeated edge is never recoloured twice.
                if let Some(&candidate) = matches.last() {
                    fallback = Some((idx, candidate));
                }
                wanted -= matches.len();
                idx += 1;
                continue;
            };
            let mut parts = Vec::with_capacity(3);
            if k > 0 {
                parts.push(Prim::Line { pts: line_pts[..=k].to_vec(), color: original, width: line_width, dash: line_dash });
            }
            parts.push(Prim::Line { pts: vec![va, vb], color, width, dash: line_dash });
            if k + 2 < line_pts.len() {
                parts.push(Prim::Line { pts: line_pts[k + 1..].to_vec(), color: original, width: line_width, dash: line_dash });
            }
            ctx.out.splice(idx..idx + 1, parts);
            replaced = true;
            break;
        }
        if !replaced
            && let Some((idx, k)) = fallback
            && let Prim::Line { pts: line_pts, color: original, width: line_width, dash: line_dash } = &ctx.out[idx]
        {
            let mut parts = Vec::with_capacity(3);
            if k > 0 {
                parts.push(Prim::Line { pts: line_pts[..=k].to_vec(), color: *original, width: *line_width, dash: *line_dash });
            }
            parts.push(Prim::Line { pts: vec![va, vb], color, width, dash: *line_dash });
            if k + 2 < line_pts.len() {
                parts.push(Prim::Line { pts: line_pts[k + 1..].to_vec(), color: *original, width: *line_width, dash: *line_dash });
            }
            ctx.out.splice(idx..idx + 1, parts);
            replaced = true;
        }
        if !replaced {
            ctx.out.push(Prim::Line { pts: vec![va, vb], color, width, dash });
        }
    }
}

/// Clips disconnected runs to the plot before drawing or smoothing them.
///
/// `pts` are plot fractions in `f64` — `(0, 0)` the plot's top-left corner and `(1, 1)` its
/// bottom-right — so clipping happens before any `f32` conversion: a raw fraction past the `f32`
/// range still clips to its visible part instead of becoming a non-finite endpoint that discards
/// the run. The clipped coordinates become pixels only here.
pub(super) fn draw_clipped_runs(ctx: &mut Ctx, pts: &[Option<(f64, f64)>], color: Rgba, plot: Bx, smooth: bool) {
    let runs = clip_unit(pts);
    let mut clipped = Vec::with_capacity(pts.len().min(MAX_LINE_PTS * 2));
    for run in runs {
        clipped.extend(run.into_iter().map(|(x, y)| Some([plot.x + x as f32 * plot.w, plot.y + y as f32 * plot.h])));
        clipped.push(None);
    }
    draw_runs(ctx, &clipped, color, 2.25, smooth.then_some(plot));
}

/// Applies series/marker overrides to the primitives emitted since `start`, including legend swatches.
pub(super) fn style_series(ctx: &mut Ctx, start: usize, spec: Option<&gridcraft_model::ChartSeriesFormat>, color: Rgba) {
    let protected = std::mem::take(&mut ctx.pattern_ranges);
    let Some(spec) = spec else { return };
    let prims: Vec<_> = ctx.out.drain(start..).collect();
    for (i, mut prim) in prims.into_iter().enumerate() {
        // Pattern fragments keep their own colours: a pattern whose background happens to equal
        // the series colour is still the pattern, not the solid fill the style replaces.
        if protected.iter().any(|(from, to)| (start + i) >= *from && (start + i) < *to) {
            ctx.out.push(prim);
            continue;
        }
        match &mut prim {
            Prim::Line { color: c, width, dash, .. } if *c == color => {
                if spec.no_line {
                    continue;
                }
                *width = spec.line_width.unwrap_or(*width);
                *dash = spec.dashed;
                *c = spec.line_color.unwrap_or(color);
            }
            Prim::Rect { fill: Some(c), stroke, .. } | Prim::Polygon { fill: c, stroke, .. } if *c == color => {
                *c = spec.fill_color.unwrap_or(color);
                if let Some(w) = spec.border_width {
                    *stroke = (w > 0.0).then_some((spec.line_color.unwrap_or(DARK_TEXT), w));
                }
            }
            Prim::Circle { cx, cy, r, fill, stroke } if *fill == Some(color) => {
                if spec.marker.as_deref() == Some("none") {
                    continue;
                }
                *r = spec.marker_size.unwrap_or(*r * 2.0) / 2.0;
                let marker_color = spec.marker_fill.unwrap_or(color);
                *fill = if spec.marker_no_fill { None } else { Some(marker_color) };
                let border_width = spec.marker_border_width.or(spec.border_width);
                let border_color = spec.marker_border_color.unwrap_or(DARK_TEXT);
                if let Some(w) = border_width {
                    *stroke = (w > 0.0).then_some((border_color, w));
                } else if spec.marker_border_color.is_some() || spec.marker_no_fill {
                    *stroke = Some((border_color, 1.0));
                }
                let (x, y, r) = (*cx, *cy, *r);
                let pts = match spec.marker.as_deref() {
                    Some("square") => Some(vec![[x - r, y - r], [x + r, y - r], [x + r, y + r], [x - r, y + r]]),
                    Some("diamond") => Some(vec![[x, y - r], [x + r, y], [x, y + r], [x - r, y]]),
                    Some("triangle") => Some(vec![[x, y - r], [x + r, y + r], [x - r, y + r]]),
                    Some("cross") => {
                        ctx.line(vec![[x - r, y - r], [x + r, y + r]], spec.marker_border_color.unwrap_or(marker_color), border_width.unwrap_or(1.5));
                        ctx.line(vec![[x - r, y + r], [x + r, y - r]], spec.marker_border_color.unwrap_or(marker_color), border_width.unwrap_or(1.5));
                        continue;
                    }
                    Some("plus") | Some("dash") => {
                        let c = spec.marker_border_color.unwrap_or(marker_color);
                        ctx.line(vec![[x - r, y], [x + r, y]], c, border_width.unwrap_or(1.5));
                        if spec.marker.as_deref() == Some("plus") {
                            ctx.line(vec![[x, y - r], [x, y + r]], c, border_width.unwrap_or(1.5));
                        }
                        continue;
                    }
                    Some("star") => {
                        let pts: Vec<_> = (0..10)
                            .map(|i| {
                                let a = -PI / 2.0 + i as f32 * PI / 5.0;
                                let radius = if i % 2 == 0 { r } else { r * 0.4 };
                                [x + radius * a.cos(), y + radius * a.sin()]
                            })
                            .collect();
                        for i in 0..pts.len() {
                            ctx.out.push(Prim::Polygon {
                                pts: vec![[x, y], pts[i], pts[(i + 1) % pts.len()]],
                                fill: fill.unwrap_or([0, 0, 0, 0]),
                                stroke: None,
                            });
                        }
                        if let Some((color, width)) = *stroke {
                            let mut closed = pts;
                            if let Some(first) = closed.first().copied() {
                                closed.push(first);
                            }
                            ctx.line(closed, color, width);
                        }
                        continue;
                    }
                    _ => None,
                };
                if let Some(pts) = pts {
                    prim = Prim::Polygon { pts, fill: fill.unwrap_or([0, 0, 0, 0]), stroke: *stroke };
                }
            }
            _ => {}
        }
        ctx.out.push(prim);
    }
}

pub(super) fn draw_area_run(ctx: &mut Ctx, mut top: Vec<[f32; 2]>, mut base: Vec<[f32; 2]>, style: AreaStyle<'_>) {
    let AreaStyle { cw, color, fill, stroke, gradient, fx } = style;
    if top.len() == 1 {
        // A single point: give it some width.
        if let (Some(t), Some(b)) = (top.first().copied(), base.first().copied()) {
            top = vec![[t[0] - cw * 0.3, t[1]], [t[0] + cw * 0.3, t[1]]];
            base = vec![[b[0] - cw * 0.3, b[1]], [b[0] + cw * 0.3, b[1]]];
        }
    }
    // Series effects with an outer shadow/glow/reflection sit behind the filled strip; inner
    // shadow/soft edge are alpha overlays painted after it. The shape is the top/baseline
    // outline; the decimated fill may differ by a few vertices at the pixel scale, which is
    // imperceptible.
    let fx = fx.filter(|e| !e.is_default());
    let mut outline = top.clone();
    outline.extend(base.iter().rev().copied());
    let shape = effects::Shape::Polygon(&outline);
    if let Some(fx) = fx {
        ctx.out.extend(effects::backdrop(&shape, color, fx));
    }
    // A gradient paints the strip as clipped band polygons (sampled to a bounded segment count).
    if let Some(g) = gradient
        && let Some(bands) = fill::area_bands(&top, &base, g)
    {
        ctx.out.extend(bands);
        if let Some(stroke) = stroke {
            ctx.out.push(Prim::Polygon { pts: outline.clone(), fill: [0, 0, 0, 0], stroke: Some(stroke) });
        }
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, color, fx));
        }
        return;
    }
    let poly = decimate_area(top, base, MAX_LINE_PTS * 2);
    let mut feathered = false;
    if poly.len() >= 3 {
        let prims = fx.and_then(|fx| effects::feathered_fill(&shape, fill, fx));
        if let Some(prims) = prims {
            ctx.out.extend(prims);
            if let Some(stroke) = stroke {
                ctx.out.push(Prim::Polygon { pts: poly, fill: [0, 0, 0, 0], stroke: Some(stroke) });
            }
            feathered = true;
        } else {
            ctx.out.push(Prim::Polygon { pts: poly, fill, stroke });
        }
    }
    if let Some(fx) = fx {
        ctx.out.extend(if feathered { effects::overlay_feathered(&shape, fx) } else { effects::overlay(&shape, color, fx) });
    }
}

#[cfg(test)]
mod smooth_tests {
    use super::*;

    #[test]
    fn long_runs_are_smoothed_uniformly_within_the_cap() {
        let plot = Bx { x: 0.0, y: 0.0, w: 3000.0, h: 100.0 };
        let pts: Vec<[f32; 2]> = (0..1500).map(|i| [i as f32 * 2.0, if i % 2 == 0 { 20.0 } else { 80.0 }]).collect();
        let out = smooth_run(pts, plot, MAX_LINE_PTS * 2);
        assert!(out.len() <= MAX_LINE_PTS * 2 + 1, "{}", out.len());
        // Two sub-segments per segment all the way to the end, not 100 each and then a straight tail.
        assert_eq!(out.len(), 1499 * 2 + 1);
        assert_eq!(out.last().copied(), Some([2998.0, 80.0]));
    }

    #[test]
    fn spline_overshoot_is_clamped_to_the_plot() {
        let plot = Bx { x: 0.0, y: 10.0, w: 300.0, h: 100.0 };
        // A step right at the plot edges: Catmull-Rom overshoots past both.
        let pts = vec![[0.0, 110.0], [100.0, 110.0], [110.0, 10.0], [200.0, 10.0], [300.0, 10.0]];
        let out = smooth_run(pts, plot, MAX_LINE_PTS * 2);
        assert!(out.len() > 5);
        assert!(out.iter().all(|p| (0.0..=300.0).contains(&p[0]) && (10.0..=110.0).contains(&p[1])));
    }

    /// Security: smoothing budgets its added points across every run of a line. A series of
    /// three-point runs between gaps used to get 100 sub-segments per run, 67 times its data.
    #[test]
    fn gap_separated_runs_share_one_smoothing_budget() {
        let plot = Bx { x: 0.0, y: 0.0, w: 1e6, h: 100.0 };
        let pts: Vec<Option<[f32; 2]>> =
            (0..100_000).map(|i| if i % 4 == 3 { None } else { Some([i as f32, if i % 2 == 0 { 20.0 } else { 80.0 }]) }).collect();
        let m = crate::ApproxMeasure;
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &m,
            format: &gridcraft_model::ChartFormat::default(),
            size: [0.0, 0.0],
            plot: None,
            picture_prims_left: super::super::MAX_CHART_PICTURE_PRIMS,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
        };
        draw_runs(&mut ctx, &pts, WHITE, 1.0, Some(plot));
        let total: usize = ctx.out.iter().map(|p| if let Prim::Line { pts, .. } = p { pts.len() } else { 0 }).sum();
        // 75,000 data points, plus at most the budget added by interpolation.
        assert!(total <= 75_000 + MAX_LINE_PTS * 2, "{total}");
        assert_eq!(ctx.out.len(), 25_000);
        // The first runs are still smoothed.
        assert!(matches!(ctx.out.first(), Some(Prim::Line { pts, .. }) if pts.len() > 3));
    }

    #[test]
    fn decimate_area_preserves_paired_vertical_strips() {
        let top: Vec<[f32; 2]> = (0..1000).map(|i| [i as f32 * 0.25, ((i * 37) % 100) as f32]).collect();
        let base: Vec<[f32; 2]> = (0..1000).map(|i| [i as f32 * 0.25, 100.0]).collect();
        let poly = decimate_area(top, base, 64);
        assert_eq!(poly.len() % 2, 0);
        let half = poly.len() / 2;
        for i in 0..half {
            assert_eq!(poly[i][0], poly[poly.len() - 1 - i][0]);
            assert_eq!(poly[poly.len() - 1 - i][1], 100.0);
        }
    }

    #[test]
    fn decimate_area_preserves_extrema_across_3000_columns() {
        // 3,000 occupied pixel columns with 6 points per column (18,000 points total),
        // where each column has distinct top and baseline extrema so the initial per-column
        // index list exceeds `MAX_LINE_PTS * 2 * 4` (6,400).
        let max = MAX_LINE_PTS * 2;
        let mut top = Vec::with_capacity(18_000);
        let mut base = Vec::with_capacity(18_000);
        for col in 0..3_000 {
            let y_top = [50.0, 20.0, 80.0, 50.0, 50.0, 50.0];
            let y_base = [150.0, 150.0, 150.0, 120.0, 180.0, 150.0];
            for s in 0..6 {
                let x = col as f32 + s as f32 * 0.1;
                top.push([x, y_top[s]]);
                base.push([x, y_base[s]]);
            }
        }
        // Plant sharp spikes on both top and baseline in interior columns.
        top[777 * 6 + 1][1] = 1.0;
        top[1999 * 6 + 2][1] = 99.0;
        base[1234 * 6 + 3][1] = 101.0;
        base[2501 * 6 + 4][1] = 199.0;

        let poly = decimate_area(top, base, max);
        assert_eq!(poly.len() % 2, 0);
        let half = poly.len() / 2;
        assert!(half <= max * 4, "retained {half} paired vertices, limit is {}", max * 4);
        for i in 0..half {
            assert_eq!(poly[i][0], poly[poly.len() - 1 - i][0]);
        }
        let top_kept = &poly[..half];
        let base_kept = &poly[half..];
        assert_eq!(top_kept.first().map(|p| p[0]), Some(0.0));
        assert_eq!(top_kept.last().map(|p| p[0]), Some(2999.5));
        assert!(top_kept.iter().any(|p| p[1] == 1.0), "top min spike preserved");
        assert!(top_kept.iter().any(|p| p[1] == 99.0), "top max spike preserved");
        assert!(base_kept.iter().any(|p| p[1] == 101.0), "base min spike preserved");
        assert!(base_kept.iter().any(|p| p[1] == 199.0), "base max spike preserved");
    }
}

#[cfg(test)]
mod marker_budget_tests {
    use super::*;
    use gridcraft_model::{ChartPointFormat, ChartSeriesFormat};

    #[test]
    fn marker_budget_reserves_only_drawable_point_overrides() {
        let mut chart = Chart::default();
        let mut style = ChartSeriesFormat::default();
        style.points.insert(0, ChartPointFormat { marker: Some("none".into()), ..Default::default() });
        style.points.insert(1, ChartPointFormat { marker: Some("square".into()), ..Default::default() });
        chart.format.series.insert(0, style);
        let pts = vec![Some([1.0, 1.0]), Some([2.0, 2.0])];
        let budget = MarkerBudget::new(&chart, 0, &pts, None);
        assert_eq!(budget.reserved, 1, "a hidden override must not hold a slot");
    }
}
