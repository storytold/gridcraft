use super::frame::Bx;
use super::{Ctx, MAX_LINE_PTS, MAX_MARKERS, Marker, MarkerSymbol, Prim, Rgba, WHITE};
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

type ClippedUnitSegment = ((f64, f64), (f64, f64), bool, bool);

/// Which plot-box boundaries come from explicitly fixed axis bounds (clipped on overshoot) vs
/// automatic axis bounds (clamped on Catmull–Rom spline overshoot so ordinary auto-axis curves
/// stay continuous without gaps).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct FixedEdges {
    pub(super) x_min: bool,
    pub(super) x_max: bool,
    pub(super) y_min: bool,
    pub(super) y_max: bool,
}

fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    (p, a.mul_add(b, -p))
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let v = s - a;
    (s, (a - (s - v)) + (b - v))
}

/// Exact intercept `y(0) = (b0 * a1 - a0 * b1) / (b0 - a0)` via 106-bit FMA double-double
/// arithmetic with power-of-2 scaling so extreme non-binary slopes (e.g. `(-3e20, -1e20) ->
/// (3e20, 1e20)`) avoid both overflow and catastrophic cancellation.
fn exact_intercept(a0: f64, a1: f64, b0: f64, b1: f64) -> Option<f64> {
    let max_c = a0.abs().max(a1.abs()).max(b0.abs()).max(b1.abs());
    let scale = if max_c > 0.0 { 2.0_f64.powi(-(max_c.log2().ceil() as i32).clamp(-1000, 1000)) } else { 1.0 };
    let (a0s, a1s, b0s, b1s) = (a0 * scale, a1 * scale, b0 * scale, b1 * scale);
    let (p1_hi, p1_lo) = two_prod(b0s, a1s);
    let (p2_hi, p2_lo) = two_prod(a0s, b1s);
    let (d_hi, d_err) = two_sum(p1_hi, -p2_hi);
    let d = d_hi + (d_err + (p1_lo - p2_lo));
    let denom = b0s - a0s;
    if denom == 0.0 || !d.is_finite() {
        return None;
    }
    let intercept = (d / denom) / scale;
    intercept.is_finite().then_some(intercept)
}

/// Exact `f64` slope-intercept clip of a normalized segment `a`–`b` against `[0, 1] × [0, 1]`.
/// Evaluates the intercept in 106-bit double-double precision so extreme zoom segments (including
/// non-binary slopes like `(-3e20, -1e20) -> (3e20, 1e20)`) avoid cancellation and keep exact slope.
fn clip_segment_unit(a: (f64, f64), b: (f64, f64)) -> Option<ClippedUnitSegment> {
    if !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
        return None;
    }
    if a.0.max(b.0) < 0.0 || a.0.min(b.0) > 1.0 || a.1.max(b.1) < 0.0 || a.1.min(b.1) > 1.0 {
        return None;
    }
    let (dx, dy) = {
        let (rx, ry) = (b.0 - a.0, b.1 - a.1);
        if rx.is_finite() && ry.is_finite() { (rx, ry) } else { (b.0 * 0.5 - a.0 * 0.5, b.1 * 0.5 - a.1 * 0.5) }
    };
    if dx == 0.0 && dy == 0.0 {
        return Some((a, b, false, false));
    }
    let cut_start = !(0.0..=1.0).contains(&a.0) || !(0.0..=1.0).contains(&a.1);
    let cut_end = !(0.0..=1.0).contains(&b.0) || !(0.0..=1.0).contains(&b.1);
    let clip_major = |a0: f64, a1: f64, b0: f64, b1: f64, d_maj: f64, d_min: f64| -> Option<((f64, f64), (f64, f64))> {
        let m = d_min / d_maj;
        let intercept = exact_intercept(a0, a1, b0, b1)?;
        let mut lo = a0.min(b0).max(0.0);
        let mut hi = a0.max(b0).min(1.0);
        if m == 0.0 {
            if !(0.0..=1.0).contains(&intercept) {
                return None;
            }
        } else {
            // Only apply a minor-axis boundary constraint when an original endpoint exceeds that
            // boundary, so extreme slopes whose intercept rounds onto 0 or 1 don't collapse inside.
            if a1.min(b1) < 0.0 {
                let u0 = -intercept / m;
                if m > 0.0 {
                    lo = lo.max(u0);
                } else {
                    hi = hi.min(u0);
                }
            }
            if a1.max(b1) > 1.0 {
                let u1 = (1.0 - intercept) / m;
                if m > 0.0 {
                    hi = hi.min(u1);
                } else {
                    lo = lo.max(u1);
                }
            }
        }
        if lo > hi {
            return None;
        }
        let (c0, c1) = if d_maj >= 0.0 { (lo, hi) } else { (hi, lo) };
        let p0 = (c0.clamp(0.0, 1.0), m.mul_add(c0, intercept).clamp(0.0, 1.0));
        let p1 = (c1.clamp(0.0, 1.0), m.mul_add(c1, intercept).clamp(0.0, 1.0));
        Some((p0, p1))
    };
    let (p0, p1) = if dx.abs() >= dy.abs() {
        clip_major(a.0, a.1, b.0, b.1, dx, dy)?
    } else {
        let ((y0, x0), (y1, x1)) = clip_major(a.1, a.0, b.1, b.0, dy, dx)?;
        ((x0, y0), (x1, y1))
    };
    Some((p0, p1, cut_start, cut_end))
}

/// Clips a normalized polyline in `f64` to `[0, 1] × [0, 1]` and maps visible sub-runs to pixels.
fn clip_unit_to_px(pts: &[(f64, f64)], plot: Bx) -> Vec<Vec<[f32; 2]>> {
    let px = |(fx, fy): (f64, f64)| [plot.x + fx as f32 * plot.w, plot.bottom() - fy as f32 * plot.h];
    let mut runs: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut cur: Vec<[f32; 2]> = Vec::new();
    for w in pts.windows(2) {
        match clip_segment_unit(w[0], w[1]) {
            Some((p, q, cut_start, cut_end)) => {
                if cut_start || cur.is_empty() {
                    if cur.len() >= 2 {
                        runs.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                    cur.push(px(p));
                }
                cur.push(px(q));
                if cut_end && cur.len() >= 2 {
                    runs.push(std::mem::take(&mut cur));
                }
            }
            None => {
                if cur.len() >= 2 {
                    runs.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            }
        }
    }
    if cur.len() >= 2 {
        runs.push(cur);
    }
    runs
}

fn reduce_runs_extrema(items: Vec<(Vec<[f32; 2]>, f32, f32)>, cap: usize) -> Vec<Vec<[f32; 2]>> {
    if items.len() <= cap {
        return items.into_iter().map(|(r, _, _)| r).collect();
    }
    let max_groups = (cap / 2).max(1);
    let group_size = items.len().div_ceil(max_groups);
    let mut kept = Vec::with_capacity(cap);
    for chunk in items.chunks(group_size) {
        let min_i = chunk.iter().enumerate().min_by(|(_, a), (_, b)| a.1.total_cmp(&b.1)).map(|(i, _)| i).unwrap_or(0);
        let max_i = chunk.iter().enumerate().max_by(|(_, a), (_, b)| a.2.total_cmp(&b.2)).map(|(i, _)| i).unwrap_or(0);
        let (first, second) = if min_i <= max_i { (min_i, max_i) } else { (max_i, min_i) };
        if let Some((r, _, _)) = chunk.get(first) {
            kept.push(r.clone());
        }
        if second != first
            && let Some((r, _, _)) = chunk.get(second)
        {
            kept.push(r.clone());
        }
    }
    kept
}

/// When clipping a dense oscillating series splits one polyline into thousands of tiny sub-pixel
/// runs, coalesces overlapping/adjacent (<= 1px) vertical intervals per pixel column (so disjoint
/// vertical clusters never bridge empty space) and reduces excess runs by preserving min/max
/// y-extrema per chunk so primitive count stays bounded.
fn bound_clipped_runs(runs: Vec<Vec<[f32; 2]>>) -> Vec<Vec<[f32; 2]>> {
    if runs.len() <= MAX_LINE_PTS {
        return runs;
    }
    let mut wide: Vec<(Vec<[f32; 2]>, f32, f32)> = Vec::new();
    let mut cols: std::collections::BTreeMap<i32, Vec<(f32, f32, f32)>> = std::collections::BTreeMap::new();
    for r in runs {
        let (mut x0, mut x1, mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
        for p in &r {
            x0 = x0.min(p[0]);
            x1 = x1.max(p[0]);
            y0 = y0.min(p[1]);
            y1 = y1.max(p[1]);
        }
        if x1 - x0 < 1.0 {
            let col = x0.floor() as i32;
            cols.entry(col).or_default().push(((x0 + x1) * 0.5, y0, y1));
        } else {
            wide.push((r, y0, y1));
        }
    }
    let mut out = reduce_runs_extrema(wide, MAX_LINE_PTS);
    let mut sub_runs: Vec<(Vec<[f32; 2]>, f32, f32)> = Vec::new();
    for (_, mut segs) in cols {
        segs.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)));
        let mut merged: Vec<(f32, f32, f32)> = Vec::new();
        for (x, y0, y1) in segs {
            if let Some(last) = merged.last_mut()
                && y0 <= last.2 + 1.0
            {
                last.2 = last.2.max(y1);
            } else {
                merged.push((x, y0, y1));
            }
        }
        for (x, y0, y1) in merged {
            sub_runs.push((vec![[x, y0], [x, y1]], y0, y1));
        }
    }
    out.extend(reduce_runs_extrema(sub_runs, MAX_LINE_PTS));
    out
}

/// Catmull–Rom interpolation in normalized `f64` coordinates using partition-of-unity Hermite
/// basis form so large outer control points (`p0`/`p3`) cannot cancel endpoint values near `t=0,1`.
fn catmull_f64(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64), t: f64) -> (f64, f64) {
    let u = 1.0 - t;
    let t2 = t * t;
    let u2 = u * u;
    let h00 = u2 * (1.0 + 2.0 * t);
    let h01 = t2 * (3.0 - 2.0 * t);
    let w_m1 = 0.5 * t * u2;
    let w_m2 = 0.5 * t2 * u;
    let eval = |a0: f64, a1: f64, a2: f64, a3: f64| h00 * a1 + h01 * a2 + w_m1 * (a2 - a0) + w_m2 * (a1 - a3);
    (eval(p0.0, p1.0, p2.0, p3.0), eval(p0.1, p1.1, p2.1, p3.1))
}

fn clamp_auto_overshoot(mut pt: (f64, f64), p1: (f64, f64), p2: (f64, f64), fixed: FixedEdges) -> (f64, f64) {
    if !fixed.x_min && p1.0 >= 0.0 && p2.0 >= 0.0 && pt.0 < 0.0 {
        pt.0 = 0.0;
    }
    if !fixed.x_max && p1.0 <= 1.0 && p2.0 <= 1.0 && pt.0 > 1.0 {
        pt.0 = 1.0;
    }
    if !fixed.y_min && p1.1 >= 0.0 && p2.1 >= 0.0 && pt.1 < 0.0 {
        pt.1 = 0.0;
    }
    if !fixed.y_max && p1.1 <= 1.0 && p2.1 <= 1.0 && pt.1 > 1.0 {
        pt.1 = 1.0;
    }
    pt
}

/// Conservative bound check: whether a Catmull–Rom segment `(p0, p1, p2, p3)` can intersect
/// `[0, 1] × [0, 1]`. Because outer basis weights satisfy `|w0|, |w3| < 0.075`, any point on
/// the curve stays within `0.15 * spread` of `[min(p1, p2), max(p1, p2)]`.
fn stencil_may_hit_unit(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64)) -> bool {
    let axis_hits = |a0: f64, a1: f64, a2: f64, a3: f64| {
        let min_all = a0.min(a1).min(a2).min(a3);
        let max_all = a0.max(a1).max(a2).max(a3);
        let margin = (max_all - min_all) * 0.16;
        let lo = a1.min(a2) - margin;
        let hi = a1.max(a2) + margin;
        hi >= 0.0 && lo <= 1.0
    };
    axis_hits(p0.0, p1.0, p2.0, p3.0) && axis_hits(p0.1, p1.1, p2.1, p3.1)
}

/// Interpolates a run in normalized `f64` coordinates before clipping: clamps spline overshoot on
/// automatic axis edges (keeping ordinary auto-axis curves unbroken) while clipping on explicitly
/// fixed axis edges (preventing flat border caps), respecting the shared smoothing budget.
fn smooth_clipped_unit(run: &[(f64, f64)], plot: Bx, budget: &mut usize, fixed: FixedEdges) -> Vec<Vec<[f32; 2]>> {
    let n = run.len();
    if n < 3 {
        return bound_clipped_runs(clip_unit_to_px(run, plot));
    }
    let at = |i: isize| -> (f64, f64) {
        let j = i.clamp(0, n as isize - 1) as usize;
        run.get(j).copied().unwrap_or((0.0, 0.0))
    };
    let mut active_segs: Vec<usize> = Vec::new();
    for i in 0..n.saturating_sub(1) {
        let (p0, p1, p2, p3) = (at(i as isize - 1), at(i as isize), at(i as isize + 1), at(i as isize + 2));
        if stencil_may_hit_unit(p0, p1, p2, p3) {
            active_segs.push(i);
        }
    }
    if active_segs.is_empty() {
        return Vec::new();
    }
    if *budget < active_segs.len() {
        return bound_clipped_runs(clip_unit_to_px(run, plot));
    }
    let steps = (*budget / active_segs.len()).clamp(1, 100);
    let mut all_runs: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut sampled: Vec<(f64, f64)> = Vec::new();
    let mut prev_seg: Option<usize> = None;
    for i in active_segs {
        if prev_seg.is_some_and(|p| p + 1 != i) {
            all_runs.extend(clip_unit_to_px(&sampled, plot));
            sampled.clear();
        }
        let (p0, p1, p2, p3) = (at(i as isize - 1), at(i as isize), at(i as isize + 1), at(i as isize + 2));
        if sampled.is_empty() {
            sampled.push(p1);
        }
        for s in 1..=steps {
            let pt = if s == steps { p2 } else { catmull_f64(p0, p1, p2, p3, s as f64 / steps as f64) };
            sampled.push(clamp_auto_overshoot(pt, p1, p2, fixed));
        }
        *budget = budget.saturating_sub(steps);
        prev_seg = Some(i);
    }
    if sampled.len() >= 2 {
        all_runs.extend(clip_unit_to_px(&sampled, plot));
    }
    bound_clipped_runs(all_runs)
}

/// Draws a polyline in normalized `[0, 1] × [0, 1]` plot coordinates split at gaps (`None`),
/// clipping in unclamped `f64` to the plot box before projecting to `f32` pixels and decimating.
/// With `smooth`, each run is interpolated with a Catmull-Rom spline before clipping (clamping
/// overshoot on auto edges and clipping on fixed edges) within a shared point budget across runs.
pub(super) fn draw_runs_unit(ctx: &mut Ctx, pts: &[Option<(f64, f64)>], plot: Bx, color: Rgba, width: f32, smooth: bool, fixed: FixedEdges) {
    let px = |(fx, fy): (f64, f64)| [plot.x + fx as f32 * plot.w, plot.bottom() - fy as f32 * plot.h];
    let mut budget = MAX_LINE_PTS * 2;
    let mut run: Vec<(f64, f64)> = Vec::new();
    for p in pts.iter().chain(std::iter::once(&None)) {
        match p {
            Some(p) if p.0.is_finite() && p.1.is_finite() => run.push(*p),
            _ => {
                if run.len() >= 2 {
                    if smooth {
                        for sub in smooth_clipped_unit(&run, plot, &mut budget, fixed) {
                            ctx.line(decimate(sub, MAX_LINE_PTS), color, width);
                        }
                    } else if run.iter().all(|(fx, fy)| (0.0..=1.0).contains(fx) && (0.0..=1.0).contains(fy)) {
                        ctx.line(decimate(run.iter().copied().map(px).collect(), MAX_LINE_PTS), color, width);
                    } else {
                        for sub in bound_clipped_runs(clip_unit_to_px(&run, plot)) {
                            ctx.line(decimate(sub, MAX_LINE_PTS), color, width);
                        }
                    }
                }
                run.clear();
            }
        }
    }
}

/// Default marker half-size (radius) in chart points when `Marker::size` is `None`.
pub(super) const DEFAULT_MARKER_RADIUS: f32 = 3.5;

/// Marker half-size (radius) in chart points: OOXML `c:size` is the marker diameter in points
/// (`2..=72`), defaulting to [`DEFAULT_MARKER_RADIUS`] when unspecified.
pub(super) fn marker_radius(marker: Marker) -> f32 {
    marker.size.map_or(DEFAULT_MARKER_RADIUS, |sz| f32::from(sz.clamp(2, 72)) * 0.5)
}

pub(super) fn draw_marker_styled(ctx: &mut Ctx, [cx, cy]: [f32; 2], r: f32, color: Rgba, symbol: MarkerSymbol, outline: Option<(Rgba, f32)>) {
    let sw = (r * 0.35).clamp(1.0, 4.0);
    match symbol {
        MarkerSymbol::None => {}
        MarkerSymbol::Auto | MarkerSymbol::Circle => {
            ctx.out.push(Prim::Circle { cx, cy, r, fill: Some(color), stroke: outline });
        }
        MarkerSymbol::Diamond => {
            let pts = vec![[cx, cy - r], [cx + r, cy], [cx, cy + r], [cx - r, cy]];
            ctx.out.push(Prim::Polygon { pts, fill: color, stroke: outline });
        }
        MarkerSymbol::Square => {
            ctx.out.push(Prim::Rect { x: cx - r, y: cy - r, w: 2.0 * r, h: 2.0 * r, fill: Some(color), stroke: outline, radius: 0.0 });
        }
        MarkerSymbol::Triangle => {
            let pts = vec![[cx, cy - r], [cx + r, cy + r], [cx - r, cy + r]];
            ctx.out.push(Prim::Polygon { pts, fill: color, stroke: outline });
        }
        MarkerSymbol::X => {
            let d = r * 0.85;
            ctx.line(vec![[cx - d, cy - d], [cx + d, cy + d]], color, sw);
            ctx.line(vec![[cx - d, cy + d], [cx + d, cy - d]], color, sw);
        }
        MarkerSymbol::Plus => {
            ctx.line(vec![[cx - r, cy], [cx + r, cy]], color, sw);
            ctx.line(vec![[cx, cy - r], [cx, cy + r]], color, sw);
        }
        MarkerSymbol::Star => {
            let d = r * 0.8;
            ctx.line(vec![[cx, cy - r], [cx, cy + r]], color, sw);
            ctx.line(vec![[cx - d, cy - d], [cx + d, cy + d]], color, sw);
            ctx.line(vec![[cx - d, cy + d], [cx + d, cy - d]], color, sw);
        }
        MarkerSymbol::Dash => {
            let hh = (r * 0.25).max(0.75);
            ctx.out.push(Prim::Rect { x: cx - r, y: cy - hh, w: 2.0 * r, h: 2.0 * hh, fill: Some(color), stroke: None, radius: 0.0 });
        }
        MarkerSymbol::Dot => {
            ctx.out.push(Prim::Circle { cx, cy, r: (r * 0.5).max(1.25), fill: Some(color), stroke: None });
        }
    }
}

pub(super) fn draw_markers(ctx: &mut Ctx, pts: impl Iterator<Item = [f32; 2]>, r: f32, color: Rgba, symbol: MarkerSymbol) {
    if symbol == MarkerSymbol::None {
        return;
    }
    let mut seen = HashSet::new();
    for p in pts {
        if seen.len() >= MAX_MARKERS {
            break;
        }
        if seen.insert(((p[0] * 0.5) as i32, (p[1] * 0.5) as i32)) {
            draw_marker_styled(ctx, p, r, color, symbol, Some((WHITE, 0.75)));
        }
    }
}

#[cfg(test)]
mod smooth_tests {
    use super::*;

    #[test]
    fn long_runs_are_smoothed_uniformly_within_the_cap() {
        let plot = Bx { x: 0.0, y: 0.0, w: 3000.0, h: 100.0 };
        let pts: Vec<Option<(f64, f64)>> = (0..1500).map(|i| Some(((i as f64 * 2.0) / 3000.0, if i % 2 == 0 { 0.8 } else { 0.2 }))).collect();
        let m = crate::ApproxMeasure;
        let mut ctx = Ctx { out: Vec::new(), m: &m };
        draw_runs_unit(&mut ctx, &pts, plot, WHITE, 1.0, true, FixedEdges::default());
        assert_eq!(ctx.out.len(), 1);
        let Some(Prim::Line { pts: out, .. }) = ctx.out.first() else { panic!("expected line") };
        assert!(out.len() <= MAX_LINE_PTS * 2 + 1, "{}", out.len());
        // Two sub-segments per segment all the way to the end, not 100 each and then a straight tail.
        assert_eq!(out.len(), 1499 * 2 + 1);
        let last = out.last().copied().unwrap();
        assert!((last[0] - 2998.0).abs() < 1e-3 && (last[1] - 80.0).abs() < 1e-3, "{last:?}");
    }

    #[test]
    fn spline_overshoot_is_clamped_to_the_plot() {
        let plot = Bx { x: 0.0, y: 10.0, w: 300.0, h: 100.0 };
        // A step right at the plot edges on automatic bounds: Catmull-Rom overshoots past both
        // and stays clamped inside the plot as one unbroken curve.
        let pts = vec![Some((0.0, 0.0)), Some((1.0 / 3.0, 0.0)), Some((11.0 / 30.0, 1.0)), Some((2.0 / 3.0, 1.0)), Some((1.0, 1.0))];
        let m = crate::ApproxMeasure;
        let mut ctx = Ctx { out: Vec::new(), m: &m };
        draw_runs_unit(&mut ctx, &pts, plot, WHITE, 1.0, true, FixedEdges::default());
        assert_eq!(ctx.out.len(), 1, "auto-axis overshoot must stay one continuous line");
        let Some(Prim::Line { pts: out, .. }) = ctx.out.first() else { panic!("expected line") };
        assert!(out.len() > 5);
        assert!(out.iter().all(|p| (0.0..=300.0).contains(&p[0]) && (10.0..=110.0).contains(&p[1])));
    }

    /// Security: smoothing budgets its added points across every run of a line. A series of
    /// three-point runs between gaps used to get 100 sub-segments per run, 67 times its data.
    #[test]
    fn gap_separated_runs_share_one_smoothing_budget() {
        let plot = Bx { x: 0.0, y: 0.0, w: 1e6, h: 100.0 };
        let pts: Vec<Option<(f64, f64)>> =
            (0..100_000).map(|i| if i % 4 == 3 { None } else { Some((i as f64 / 1e6, if i % 2 == 0 { 0.8 } else { 0.2 })) }).collect();
        let m = crate::ApproxMeasure;
        let mut ctx = Ctx { out: Vec::new(), m: &m };
        draw_runs_unit(&mut ctx, &pts, plot, WHITE, 1.0, true, FixedEdges::default());
        let total: usize = ctx.out.iter().map(|p| if let Prim::Line { pts, .. } = p { pts.len() } else { 0 }).sum();
        // 75,000 data points, plus at most the budget added by interpolation.
        assert!(total <= 75_000 + MAX_LINE_PTS * 2, "{total}");
        assert_eq!(ctx.out.len(), 25_000);
        // The first runs are still smoothed.
        assert!(matches!(ctx.out.first(), Some(Prim::Line { pts, .. }) if pts.len() > 3));
    }

    #[test]
    fn catmull_endpoint_does_not_cancel_against_huge_neighbor() {
        let p = catmull_f64((0.0, 0.5), (1.0 / 3.0, 0.5), (2.0 / 3.0, 0.5), (1.0, 1e20), 1.0);
        assert_eq!(p, (2.0 / 3.0, 0.5));
        let p0 = catmull_f64((0.0, 1e20), (1.0 / 3.0, 0.5), (2.0 / 3.0, 0.5), (1.0, 0.5), 0.0);
        assert_eq!(p0, (1.0 / 3.0, 0.5));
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
