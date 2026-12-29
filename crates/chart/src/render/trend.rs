use super::frame::{Bx, value_range};
use super::lines::decimate;
use super::{
    ChartKind, Ctx, HAlign, LABEL_SIZE, LineDash, MAX_CATS, MAX_LINE_PTS, MAX_TRENDLINES, Prim, SeriesData, TEXT, TrendlineKind, VAlign,
    fit_trendline, moving_average, place_group,
};

// ---------------------------------------------------------------- trendlines

/// Samples along a regression trendline.
const TREND_STEPS: usize = 200;

/// Whether series drawn as `k` show trendlines (Excel offers them on 2-D unstacked column,
/// bar, line, area, scatter and bubble charts).
pub fn supports_trendline(k: ChartKind) -> bool {
    use ChartKind::*;
    matches!(k, ColumnClustered | BarClustered | Line | LineMarkers | Area | Scatter | ScatterLines | Bubble)
}

/// A forecast distance as drawn: finite, non-negative and bounded.
fn forecast(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 { v.min(1e9) } else { 0.0 }
}

/// Most empty category slots a forward forecast may add after `ncat` categories: four times the
/// data (at least 32), and never past `MAX_CATS` in total. A larger forecast would shrink every
/// column to nothing.
pub(super) fn max_forward_slots(ncat: usize) -> f64 {
    (ncat.saturating_mul(4).max(32)).min(MAX_CATS.saturating_sub(ncat)) as f64
}

/// Longest forward forecast among `s`'s regression trendlines.
pub(super) fn max_forward(s: &SeriesData) -> f64 {
    s.trendlines.iter().filter(|t| !matches!(t.spec.kind, TrendlineKind::MovingAverage(_))).map(|t| forecast(t.spec.forward)).fold(0.0, f64::max)
}

/// Longest backward forecast among `s`'s regression trendlines.
pub(super) fn max_backward(s: &SeriesData) -> f64 {
    s.trendlines.iter().filter(|t| !matches!(t.spec.kind, TrendlineKind::MovingAverage(_))).map(|t| forecast(t.spec.backward)).fold(0.0, f64::max)
}

pub(super) type ClippedSegment = ((f64, f64), (f64, f64), bool, bool);

/// Axis clipping interval: entry parameter + edge, exit parameter + edge.
type AxisClip = Option<(f64, (bool, f64), f64, (bool, f64))>;

/// Parameter where the coordinate `a`–`b` crosses `bound`, computed after scaling so opposite
/// huge finite endpoints do not overflow to infinity.
fn edge_t(a: f64, b: f64, bound: f64) -> f64 {
    let scale = a.abs().max(b.abs()).max(bound.abs()).max(1.0);
    ((bound / scale) - (a / scale)) / ((b / scale) - (a / scale))
}

/// Liang–Barsky: the part of segment `a`–`b` inside the unit square, with whether the start and
/// end were cut. Boundary intersections are solved per constrained axis up to scaling, so a
/// very steep finite segment (e.g. ±1e20 or ±1e308) keeps distinct visible crossings instead
/// of rounding its two parameter values together.
pub(super) fn clip_segment(a: (f64, f64), b: (f64, f64)) -> Option<ClippedSegment> {
    let axis = |a0: f64, b0: f64, is_x: bool| -> AxisClip {
        if a0 == b0 {
            return (0.0..=1.0).contains(&a0).then_some((f64::NEG_INFINITY, (is_x, 0.0), f64::INFINITY, (is_x, 0.0)));
        }
        let (t0, t1, b0, b1) =
            if a0 < b0 { (edge_t(a0, b0, 0.0), edge_t(a0, b0, 1.0), 0.0, 1.0) } else { (edge_t(a0, b0, 1.0), edge_t(a0, b0, 0.0), 1.0, 0.0) };
        Some((t0, (is_x, b0), t1, (is_x, b1)))
    };
    let (x_enter, enter_edge, x_exit, exit_edge) = axis(a.0, b.0, true)?;
    let (y_enter, y_enter_edge, y_exit, y_exit_edge) = match axis(a.1, b.1, false) {
        Some((e, ee, x, xe)) => (e, ee, x, xe),
        None => return None,
    };
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    let mut start_edge = None;
    let mut end_edge = None;
    for (t, edge) in [(x_enter, enter_edge), (y_enter, y_enter_edge)] {
        if t > t0 {
            t0 = t;
            start_edge = Some(edge);
        }
    }
    for (t, edge) in [(x_exit, exit_edge), (y_exit, y_exit_edge)] {
        if t < t1 {
            t1 = t;
            end_edge = Some(edge);
        }
    }
    if t0 > t1 || t0 > 1.0 || t1 < 0.0 {
        return None;
    }
    let boundary_point = |t: f64, edge: Option<(bool, f64)>| -> (f64, f64) {
        match edge {
            Some((true, bound)) => (bound, a.1 * (1.0 - t) + b.1 * t),
            Some((false, bound)) => (a.0 * (1.0 - t) + b.0 * t, bound),
            None => (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)),
        }
    };
    let p = if t0 > 0.0 { boundary_point(t0, start_edge) } else { a };
    let q = if t1 < 1.0 { boundary_point(t1, end_edge) } else { b };
    Some((p, q, t0 > 0.0, t1 < 1.0))
}

/// Clips a sampled polyline in plot fractions (`None` = gap) to the plot box (the unit
/// square), returning the visible runs.
pub(super) fn clip_unit(pts: &[Option<(f64, f64)>]) -> Vec<Vec<(f64, f64)>> {
    let ok = |p: &(f64, f64)| p.0.is_finite() && p.1.is_finite();
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut run: Vec<(f64, f64)> = Vec::new();
    for w in pts.windows(2) {
        // Clip the finite endpoints directly: clamping them to ±1e9 first moves the intersection
        // on tiny spans (the ratio, and so the visible slope, must be preserved).
        let seg = match w {
            [Some(a), Some(b)] if ok(a) && ok(b) => clip_segment(*a, *b),
            _ => None,
        };
        match seg {
            Some((p, q, cut_start, cut_end)) if p.0.is_finite() && p.1.is_finite() && q.0.is_finite() && q.1.is_finite() => {
                if cut_start || run.is_empty() {
                    if run.len() >= 2 {
                        runs.push(std::mem::take(&mut run));
                    }
                    run.clear();
                    run.push(p);
                }
                run.push(q);
                if cut_end {
                    runs.push(std::mem::take(&mut run));
                }
            }
            _ => {
                if run.len() >= 2 {
                    runs.push(std::mem::take(&mut run));
                }
                run.clear();
            }
        }
    }
    if run.len() >= 2 {
        runs.push(run);
    }
    runs
}

/// Draws `s`'s trendlines fitted to its plotted points `pts` (data x, y). `frac` maps data to
/// fractions of the plot box (0..1 inside, along the x and y axes), `px` fractions to pixels.
/// Equation and R² label lines are appended to `labels`. Degenerate fits draw nothing.
pub(super) fn draw_trendlines(
    ctx: &mut Ctx,
    s: &SeriesData,
    pts: &[(f64, f64)],
    frac: &dyn Fn(f64, f64) -> (f64, f64),
    px: &dyn Fn((f64, f64)) -> [f32; 2],
    labels: &mut Vec<String>,
    window: (f64, f64),
) {
    let Some((xlo, xhi)) = value_range(pts.iter().map(|p| p.0)) else { return };
    for t in s.trendlines.iter().take(MAX_TRENDLINES) {
        let spec = &t.spec;
        let samples: Vec<Option<(f64, f64)>> = match spec.kind {
            TrendlineKind::MovingAverage(p) => moving_average(pts, p).into_iter().map(|(x, y)| Some(frac(x, y))).collect(),
            _ => {
                let Some(fit) = fit_trendline(spec, pts) else { continue };
                // Sample only the part of the forecast that is on the plot.
                let (lo, hi) = ((xlo - forecast(spec.backward)).max(window.0), (xhi + forecast(spec.forward)).min(window.1));
                if spec.display_equation {
                    labels.push(fit.equation());
                }
                if spec.display_r_squared {
                    labels.push(fit.r_squared());
                }
                (0..=TREND_STEPS)
                    .map(|i| {
                        let x = lo + (hi - lo) * i as f64 / TREND_STEPS as f64;
                        fit.eval(x).map(|y| frac(x, y))
                    })
                    .collect()
            }
        };
        let width = spec.width.filter(|w| w.is_finite()).unwrap_or(1.5).clamp(0.25, 12.0);
        let dash = spec.dash != Some(LineDash::Solid);
        for run in clip_unit(&samples) {
            let line = decimate(run.into_iter().map(px).collect(), MAX_LINE_PTS);
            if line.len() >= 2 {
                ctx.out.push(Prim::Line { pts: line, color: t.color, width, dash });
            }
        }
    }
}

/// Trendline equation / R² labels, stacked in the plot's top-right corner.
pub(super) fn draw_trend_labels(ctx: &mut Ctx, plot: Bx, labels: &[String]) {
    let start = ctx.out.len();
    let size = ctx.font_size("trendline", LABEL_SIZE);
    let lh = size * 1.3;
    for (i, t) in labels.iter().enumerate() {
        let y = plot.y + 4.0 + i as f32 * lh;
        if y + lh > plot.bottom() {
            break;
        }
        let style = ctx.format.text_style("trendline");
        let t = ctx.fit_styled(t, size, plot.w - 8.0, style.bold.unwrap_or(false), &style);
        ctx.text_role("trendline", plot.right() - 4.0, y, &t, size, TEXT, HAlign::Right, VAlign::Top);
    }
    if let Some(position) = ctx.format.trendline_label_position {
        place_group(ctx, start, position, plot);
    }
}

#[cfg(test)]
mod tests {
    use super::clip_segment;

    #[test]
    fn huge_finite_crossings_stay_distinct() {
        let (p, q, cut_start, cut_end) = clip_segment((0.0, -1e20), (1.0, 1e20)).expect("clipped");
        assert!(cut_start && cut_end);
        assert!((p.0 - 0.5).abs() < 1e-9 && p.1 == 0.0, "enters the bottom edge: {p:?}");
        assert!((q.0 - 0.5).abs() < 1e-9 && q.1 == 1.0, "exits the top edge: {q:?}");
    }
}
