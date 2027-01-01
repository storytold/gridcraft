use super::cartesian::clip_plot;
use super::effects;
use super::fill;
use super::frame::Bx;
use super::points;
use super::trend::clip_unit;
use super::{Ctx, DARK_TEXT, MAX_LINE_PTS, MAX_MARKERS, PI, Prim, Rgba, WHITE};
use crate::Chart;
use gridcraft_model::{ChartEffects, ChartGradient};
use std::collections::HashSet;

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

pub(super) fn draw_markers(ctx: &mut Ctx, pts: impl Iterator<Item = [f32; 2]>, r: f32, color: Rgba) {
    let mut seen = HashSet::new();
    for p in pts {
        if seen.len() >= MAX_MARKERS {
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
pub(super) fn draw_base_markers(ctx: &mut Ctx, chart: &Chart, si: usize, pts: &[Option<[f32; 2]>], r: f32, color: Rgba, plot: Option<Bx>) {
    let inside = |p: &[f32; 2]| plot.is_none_or(|b| inside_plot(*p, b));
    if !points::has_overrides(chart, si) {
        let it = pts.iter().flatten().copied();
        match plot {
            Some(b) => draw_markers(ctx, it.filter(|p| inside_plot(*p, b)), r, color),
            None => draw_markers(ctx, it, r, color),
        }
        return;
    }
    let mut seen = HashSet::new();
    for (j, p) in pts.iter().enumerate() {
        let Some(p) = p else { continue };
        if !inside(p) || points::hides_marker(chart, si, j) || points::replaces_marker(chart, si, j) {
            continue;
        }
        if seen.len() >= MAX_MARKERS {
            break;
        }
        if seen.insert(((p[0] * 0.5) as i32, (p[1] * 0.5) as i32)) {
            ctx.out.push(Prim::Circle { cx: p[0], cy: p[1], r, fill: Some(color), stroke: Some((WHITE, 0.75)) });
        }
    }
}

/// Markers a point's own format asks for, drawn over the series-styled line and markers.
pub(super) fn draw_point_markers(ctx: &mut Ctx, chart: &Chart, si: usize, pts: &[Option<[f32; 2]>], r: f32, color: Rgba, plot: Option<Bx>) {
    if !points::has_overrides(chart, si) {
        return;
    }
    let inside = |p: &[f32; 2]| plot.is_none_or(|b| inside_plot(*p, b));
    let mut drawn = 0usize;
    for (j, p) in pts.iter().enumerate() {
        let Some(p) = p else { continue };
        if !inside(p) || drawn >= MAX_MARKERS {
            continue;
        }
        if let Some(m) = points::mark(chart, si, j, r, color) {
            points::draw_mark(ctx, *p, &m);
            drawn += 1;
        }
    }
}

/// The base polyline with segments replaced by a point override removed, so the styled segment is
/// painted once instead of over the series stroke.
pub(super) fn base_without_point_segments(chart: &Chart, si: usize, pts: &[Option<[f32; 2]>]) -> Vec<Option<[f32; 2]>> {
    if !points::has_overrides(chart, si) {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(pts.len());
    for (j, p) in pts.iter().enumerate() {
        if j > 0
            && points::point(chart, si, j).is_some_and(|point| point.line_color.is_some() || point.line_width.is_some())
            && out.last().is_some_and(Option::is_some)
        {
            out.push(None);
        }
        out.push(*p);
    }
    out
}

/// Redraws the segments that end at a point with the point's line colour. The segment runs from
/// the previous plotted point, so a gap (or a point outside the plot) keeps the series colour.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_point_segments(
    ctx: &mut Ctx,
    chart: &Chart,
    si: usize,
    pts: &[Option<[f32; 2]>],
    width: f32,
    color: Rgba,
    plot: Option<Bx>,
    dashed: bool,
) {
    if !points::has_overrides(chart, si) {
        return;
    }
    let inside = |p: &[f32; 2]| plot.is_none_or(|b| inside_plot(*p, b));
    for (j, p) in pts.iter().enumerate().skip(1) {
        let Some(point) = points::point(chart, si, j) else { continue };
        if point.line_color.is_none() && point.line_width.is_none() {
            continue;
        }
        let (Some(a), Some(b)) = (pts.get(j - 1).copied().flatten(), p.as_ref().copied()) else { continue };
        let segment = match plot {
            Some(bounds) => clip_segment(a, b, bounds),
            None if inside(&a) && inside(&b) => Some((a, b)),
            None => None,
        };
        if let Some((a, b)) = segment {
            let width = point.line_width.unwrap_or(width);
            if width <= 0.0 {
                continue;
            }
            ctx.out.push(Prim::Line { pts: vec![a, b], color: point.line_color.unwrap_or(color), width, dash: dashed });
        }
    }
}

/// The visible part of segment `a`–`b` inside `plot`, or `None` when it misses the plot.
pub(super) fn clip_segment(a: [f32; 2], b: [f32; 2], plot: Bx) -> Option<([f32; 2], [f32; 2])> {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    for (p, q) in [(-dx, a[0] - plot.x), (dx, plot.right() - a[0]), (-dy, a[1] - plot.y), (dy, plot.bottom() - a[1])] {
        if p.abs() < f32::EPSILON {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let r = q / p;
        if p < 0.0 {
            if r > t1 {
                return None;
            }
            t0 = t0.max(r);
        } else {
            if r < t0 {
                return None;
            }
            t1 = t1.min(r);
        }
    }
    (t0 <= t1).then(|| {
        let at = |t: f32| [a[0] + dx * t, a[1] + dy * t];
        (at(t0), at(t1))
    })
}

/// Clips disconnected runs to the plot before drawing or smoothing them.
pub(super) fn draw_clipped_runs(ctx: &mut Ctx, pts: &[Option<[f32; 2]>], color: Rgba, plot: Bx, smooth: bool) {
    let units: Vec<_> = pts.iter().map(|p| p.map(|p| (((p[0] - plot.x) / plot.w) as f64, ((p[1] - plot.y) / plot.h) as f64))).collect();
    draw_clipped_units(ctx, &units, color, plot, smooth);
}

/// [`draw_clipped_runs`] from plot fractions kept in f64, so an extreme but finite data value is
/// clipped before it is narrowed to f32.
pub(super) fn draw_clipped_units(ctx: &mut Ctx, units: &[Option<(f64, f64)>], color: Rgba, plot: Bx, smooth: bool) {
    let runs = clip_unit(units);
    let mut clipped = Vec::with_capacity(units.len().min(MAX_LINE_PTS * 2));
    for run in runs {
        clipped.extend(run.into_iter().map(|(x, y)| Some([plot.x + x as f32 * plot.w, plot.y + y as f32 * plot.h])));
        clipped.push(None);
    }
    draw_runs(ctx, &clipped, color, 2.25, smooth.then_some(plot));
}

/// Applies series/marker overrides to the primitives emitted since `start`, including legend swatches.
pub(super) fn style_series(ctx: &mut Ctx, start: usize, spec: Option<&gridcraft_model::ChartSeriesFormat>, color: Rgba) {
    let mut protected = std::mem::take(&mut ctx.pattern_ranges);
    let Some(spec) = spec else { return };
    protected.sort_unstable_by_key(|range| range.0);
    let prims: Vec<_> = ctx.out.drain(start..).collect();
    let mut protected_at = 0usize;
    for (i, mut prim) in prims.into_iter().enumerate() {
        let index = start + i;
        while protected_at < protected.len() && protected[protected_at].1 <= index {
            protected_at += 1;
        }
        // Pattern fragments keep their own colours: a pattern whose background happens to equal
        // the series colour is still the pattern, not the solid fill the style replaces.
        if protected.get(protected_at).is_some_and(|(from, to)| index >= *from && index < *to) {
            ctx.out.push(prim);
            continue;
        }
        match &mut prim {
            Prim::Line { color: c, width, dash, .. } if *c == color => {
                if spec.no_line {
                    continue;
                }
                // A resolved width of zero suppresses the stroke: finalization would clamp a
                // zero-width line up to a visible hairline.
                let resolved = spec.line_width.unwrap_or(*width);
                if resolved <= 0.0 {
                    continue;
                }
                *width = resolved;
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

/// The fill, effects and configured border one area run paints with.
pub(super) struct AreaFill<'a> {
    pub color: Rgba,
    pub gradient: Option<&'a ChartGradient>,
    pub fx: Option<&'a ChartEffects>,
    /// Configured border drawn over a raster replacement fill.
    pub border: Option<(Rgba, f32)>,
    /// Plot rectangle the fill geometry is clipped to; backdrop and overlay effects stay outside it.
    pub clip: Option<Bx>,
}

/// The area's configured border, drawn as runs of the original contour clipped to the plot: every
/// segment is clipped on its own, so the border keeps the contour's shape and gains no straight
/// edge along the plot boundary.
pub(super) fn area_border_runs(top: &[[f32; 2]], base: &[[f32; 2]], plot: Bx, stroke: (Rgba, f32)) -> Vec<Prim> {
    let (color, width) = stroke;
    let mut contour: Vec<[f32; 2]> = top.to_vec();
    contour.extend(base.iter().rev().copied());
    contour.push(contour[0]);
    let mut out = Vec::new();
    let mut run: Vec<[f32; 2]> = Vec::new();
    for pair in contour.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        match clip_segment(a, b, plot) {
            Some((sa, sb)) => {
                if run.last().is_some_and(|last| *last == sa) {
                    run.push(sb);
                } else {
                    if run.len() >= 2 {
                        out.push(Prim::Line { pts: std::mem::take(&mut run), color, width, dash: false });
                    }
                    run = vec![sa, sb];
                }
            }
            None => {
                if run.len() >= 2 {
                    out.push(Prim::Line { pts: std::mem::take(&mut run), color, width, dash: false });
                }
                run.clear();
            }
        }
    }
    if run.len() >= 2 {
        out.push(Prim::Line { pts: run, color, width, dash: false });
    }
    out
}

/// Pushes one fill-geometry primitive: a polygon is clipped to `clip`, while effects bypass it.
fn push_fill(ctx: &mut Ctx, prim: Prim, clip: Option<Bx>) {
    match prim {
        Prim::Polygon { pts, fill, stroke } => {
            let pts = match clip {
                Some(plot) => clip_plot(&pts, plot),
                None => pts,
            };
            if pts.len() >= 3 {
                ctx.out.push(Prim::Polygon { pts, fill, stroke });
            }
        }
        other => ctx.out.push(other),
    }
}

pub(super) fn draw_area_run(ctx: &mut Ctx, mut top: Vec<[f32; 2]>, mut base: Vec<[f32; 2]>, cw: f32, fill: AreaFill<'_>) {
    let AreaFill { color, gradient, fx, border, clip } = fill;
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
    // The configured border follows the original contour, clipped to the plot: the clipped fill
    // polygon's straight plot edges are not part of the area's shape.
    let border_runs = match (border, clip) {
        (Some(stroke), Some(plot)) => area_border_runs(&top, &base, plot, stroke),
        _ => Vec::new(),
    };
    // A gradient paints the strip as clipped band polygons (sampled to a bounded segment count).
    // Automatic backdrop/overlay effects follow the rendered gradient midpoint, as wedges do, and
    // keep the solid colour when the banding is unavailable.
    let bands = gradient.and_then(|g| fill::area_bands(&top, &base, g));
    let effect_color = if bands.is_some() { gradient.map_or(color, fill::mid_color) } else { color };
    if let Some(fx) = fx {
        // Resolved backdrop primitives (outer shadow, glow, reflection strips) keep their own
        // colours and strokes: restyling them would recolour reflection strips and stroke each
        // band with the series border.
        let from = ctx.out.len();
        ctx.out.extend(effects::backdrop(&shape, effect_color, fx, &mut ctx.raster, false));
        if ctx.out.len() > from {
            ctx.pattern_ranges.push((from, ctx.out.len()));
        }
    }
    if let Some(bands) = bands {
        // The bands are the fill and the border is its own contour runs: the series style pass
        // must not stroke the bands or widen the configured border.
        let from = ctx.out.len();
        for prim in bands {
            push_fill(ctx, prim, clip);
        }
        ctx.out.extend(border_runs);
        ctx.pattern_ranges.push((from, ctx.out.len()));
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, effect_color, fx, &mut ctx.raster, effects::FillFilter::Skipped));
        }
        return;
    }
    let mut soft_edge_applied = false;
    let filtered = fx.and_then(|fx| effects::filtered_fill(&shape, effect_color, fx, &mut ctx.raster, &mut soft_edge_applied));
    let replacement = filtered.is_none().then(|| fx.and_then(|fx| effects::fallback_fill(&shape, color, fx))).flatten();
    if replacement.is_some() {
        soft_edge_applied = true;
    }
    let fill_filter = if soft_edge_applied {
        effects::FillFilter::Rasterised { soft_edge: true }
    } else if filtered.is_some() {
        effects::FillFilter::Rasterised { soft_edge: false }
    } else {
        effects::FillFilter::Unavailable
    };
    if let Some(prims) = replacement {
        // The fallback fill is the area's fill geometry: the series style pass must not add the
        // configured border to the inset core (it would move the border inward by the soft-edge
        // radius); the border is emitted as its own runs below.
        let from = ctx.out.len();
        for prim in prims {
            push_fill(ctx, prim, clip);
        }
        ctx.out.extend(border_runs);
        ctx.pattern_ranges.push((from, ctx.out.len()));
    } else if let Some(prim) = filtered {
        // A raster filter replaces the fill polygon with an image, which the series style pass
        // cannot stroke: emit the configured border as its own runs over the replacement.
        let from = ctx.out.len();
        ctx.out.push(prim);
        ctx.out.extend(border_runs);
        ctx.pattern_ranges.push((from, ctx.out.len()));
    } else {
        // The solid fill is protected from the series style pass: its colour is already the
        // resolved override and the border comes from the clipped contour runs, so the style
        // pass must not stroke the clipped polygon (which would add a false edge along the plot).
        let from = ctx.out.len();
        let poly = decimate_area(top, base, MAX_LINE_PTS * 2);
        if poly.len() >= 3 {
            push_fill(ctx, Prim::Polygon { pts: poly, fill: color, stroke: None }, clip);
        }
        ctx.out.extend(border_runs);
        ctx.pattern_ranges.push((from, ctx.out.len()));
    }
    if let Some(fx) = fx {
        ctx.out.extend(effects::overlay(&shape, effect_color, fx, &mut ctx.raster, fill_filter));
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
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            tile_groups: Vec::new(),
            legend_ranges: Vec::new(),
            label_ranges: Vec::new(),
            raster: Default::default(),
            image_tiles: fill::MAX_DRAWING_IMAGE_TILES,
            pattern_left: crate::render::pattern::MAX_DRAWING_PATTERN_PRIMS,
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

    #[test]
    fn a_gradient_area_still_draws_its_configured_border() {
        let format = gridcraft_model::ChartFormat::default();
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &crate::ApproxMeasure,
            format: &format,
            size: [0.0, 0.0],
            plot: None,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            tile_groups: Vec::new(),
            legend_ranges: Vec::new(),
            label_ranges: Vec::new(),
            raster: Default::default(),
            image_tiles: super::super::fill::MAX_DRAWING_IMAGE_TILES,
            pattern_left: super::super::pattern::MAX_DRAWING_PATTERN_PRIMS,
        };
        let top = vec![[0.0, 10.0], [100.0, 10.0], [200.0, 10.0]];
        let base = vec![[0.0, 100.0], [100.0, 100.0], [200.0, 100.0]];
        let gradient = ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
        let border = [12, 34, 56, 255];
        let fill = AreaFill {
            color: [0, 0, 255, 255],
            gradient: Some(&gradient),
            fx: None,
            border: Some((border, 2.0)),
            clip: Some(Bx { x: 0.0, y: 0.0, w: 200.0, h: 100.0 }),
        };
        draw_area_run(&mut ctx, top, base, 10.0, fill);
        assert!(
            ctx.out.iter().any(|p| matches!(p, Prim::Line { color, width, .. } if *color == border && (*width - 2.0).abs() < 0.01)),
            "the configured border is emitted with the gradient bands"
        );
        assert!(ctx.out.iter().all(|p| !matches!(p, Prim::Polygon { stroke: Some(_), .. })), "the gradient bands stay unstroked");
    }

    #[test]
    fn area_gradient_effects_follow_the_rendered_midpoint() {
        let format = gridcraft_model::ChartFormat::default();
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &crate::ApproxMeasure,
            format: &format,
            size: [0.0, 0.0],
            plot: None,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            tile_groups: Vec::new(),
            legend_ranges: Vec::new(),
            label_ranges: Vec::new(),
            raster: Default::default(),
            image_tiles: super::super::fill::MAX_DRAWING_IMAGE_TILES,
            pattern_left: super::super::pattern::MAX_DRAWING_PATTERN_PRIMS,
        };
        let top = vec![[0.0, 10.0], [100.0, 10.0], [200.0, 10.0]];
        let base = vec![[0.0, 100.0], [100.0, 100.0], [200.0, 100.0]];
        let gradient = ChartGradient::two_stop([255, 0, 0, 255], [255, 0, 0, 255]);
        let fx = ChartEffects {
            reflection: Some(gridcraft_model::ChartReflection {
                start_alpha: Some(100),
                end_alpha: Some(100),
                distance: Some(2.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let fill = AreaFill { color: [0, 0, 255, 255], gradient: Some(&gradient), fx: Some(&fx), border: None, clip: None };
        draw_area_run(&mut ctx, top, base, 10.0, fill);
        let first = ctx.out.first().expect("reflection strips precede the gradient bands");
        let Prim::Polygon { fill, .. } = first else { panic!("reflection strip is a polygon: {first:?}") };
        assert_eq!(&fill[..3], &[255, 0, 0], "automatic reflection colour follows the gradient midpoint: {fill:?}");
        assert!(
            ctx.out.iter().any(|p| matches!(p, Prim::Polygon { pts, fill, .. }
                if fill[..3] == [255, 0, 0] && pts.iter().all(|q| q[1] <= 100.5))),
            "the gradient bands still paint inside the area"
        );
    }
}
