//! In-cell sparklines.

use gridcraft_model::SparklineKind;

use crate::render::{DOWN, MIN_BAR_PX, finalize};
use crate::resolve::MAX_POINTS;
use crate::{Prim, Rgba};

/// Draws a sparkline into a `w`×`h` box at the origin. Gaps (`None`) break lines; column and
/// win/loss sparklines draw negatives in our "down" red.
pub fn render_sparkline(kind: SparklineKind, values: &[Option<f64>], color: Rgba, markers: bool, w: f32, h: f32) -> Vec<Prim> {
    render(kind, values, color, markers, w, h, true)
}

/// Draws a sparkline for vector output, keeping each column or win/loss bar's geometry when zoomed.
pub fn render_sparkline_vector(kind: SparklineKind, values: &[Option<f64>], color: Rgba, markers: bool, w: f32, h: f32) -> Vec<Prim> {
    render(kind, values, color, markers, w, h, false)
}

fn render(kind: SparklineKind, values: &[Option<f64>], color: Rgba, markers: bool, w: f32, h: f32, merge_dense_bars: bool) -> Vec<Prim> {
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 || w > 1e6 || h > 1e6 {
        return vec![];
    }
    // Non-finite values are gaps; the rest is read in place, without a cleaned copy.
    let vals = values.get(..MAX_POINTS).unwrap_or(values);
    let clean = |v: &Option<f64>| v.filter(|x| x.is_finite()).map(|x| x.clamp(-1e300, 1e300));
    let (lo, hi) = vals.iter().filter_map(clean).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
    let n = vals.len();
    if n == 0 {
        return vec![];
    }
    let pad = (h * 0.1).clamp(0.5, 2.0);
    let (x0, y0, iw, ih) = (pad, pad, (w - 2.0 * pad).max(0.5), (h - 2.0 * pad).max(0.5));
    let mut out = Vec::new();
    if !lo.is_finite() {
        return out;
    }
    match kind {
        SparklineKind::Line => {
            const MAX_UNSAMPLED_RUN: usize = 4000;
            let span = hi - lo;
            let fy = |v: f64| {
                let f = if span > 0.0 { ((v - lo) / span) as f32 } else { 0.5 };
                y0 + ih - f * ih
            };
            let fx = |j: usize| if n > 1 { x0 + j as f32 / (n - 1) as f32 * iw } else { x0 + iw / 2.0 };
            let line = |pts| Prim::Line { pts, color, width: 1.25, dash: false };
            // Each pixel column of a long run as [first, lowest, highest, last] (index, value).
            let emit = |col: [(usize, f64); 4], pts: &mut Vec<[f32; 2]>| {
                let mut col = col;
                col.sort_unstable_by_key(|p| p.0);
                let mut last = usize::MAX;
                for (j, v) in col {
                    if j != last {
                        pts.push([fx(j), fy(v)]);
                        last = j;
                    }
                }
            };
            let mut start = 0;
            for run in vals.split(|v| clean(v).is_none()) {
                let pts: Vec<[f32; 2]> = if run.len() <= MAX_UNSAMPLED_RUN {
                    run.iter().enumerate().filter_map(|(k, v)| clean(v).map(|v| [fx(start + k), fy(v)])).collect()
                } else {
                    // A long run keeps the first, lowest, highest and last point of each pixel
                    // column, so a single spike still shows. Only the kept points are projected.
                    let mut pts = Vec::new();
                    let mut k = 0;
                    while let Some(first) = run.get(k).and_then(clean) {
                        // Points are evenly spaced: estimate where this pixel column ends from
                        // the index, then settle it on the drawn x.
                        let x = fx(start + k).floor();
                        let guess = ((x + 1.0 - x0) / iw * (n - 1) as f32).max(0.0) as usize;
                        let mut end = guess.saturating_sub(start).clamp(k + 1, run.len());
                        while end < run.len() && fx(start + end).floor() == x {
                            end += 1;
                        }
                        while end > k + 1 && fx(start + end - 1).floor() != x {
                            end -= 1;
                        }
                        let mut col = [(k, first); 4];
                        for (i, v) in run.iter().enumerate().take(end).skip(k + 1) {
                            let Some(v) = clean(v) else { continue };
                            if v < col[1].1 {
                                col[1] = (i, v);
                            }
                            if v > col[2].1 {
                                col[2] = (i, v);
                            }
                            col[3] = (i, v);
                        }
                        emit(col.map(|(i, v)| (start + i, v)), &mut pts);
                        k = end;
                    }
                    pts
                };
                if pts.len() >= 2 {
                    out.push(line(pts));
                }
                start += run.len() + 1;
            }
            if markers || n == 1 {
                let r = (h * 0.08).clamp(1.0, 3.0);
                let step = (n / 500).max(1);
                for (j, v) in vals.iter().enumerate().step_by(step) {
                    if let Some(v) = clean(v) {
                        out.push(Prim::Circle { cx: fx(j), cy: fy(v), r, fill: Some(color), stroke: None });
                    }
                }
            }
        }
        SparklineKind::Column | SparklineKind::WinLoss => {
            let slot = iw / n as f32;
            let bw = (slot * 0.8).max(MIN_BAR_PX);
            let win = kind == SparklineKind::WinLoss;
            let (lo0, hi0) = if win { (-1.0, 1.0) } else { (lo.min(0.0), hi.max(0.0)) };
            let span = hi0 - lo0;
            let fy = |v: f64| if span > 0.0 { y0 + ih - ((v - lo0) / span) as f32 * ih } else { y0 + ih };
            let base = fy(0.0);
            // Each bar as (negative, [x, y, w, h]).
            let bars = vals.iter().enumerate().filter_map(|(j, v)| {
                let v = clean(v)?;
                let v = if win { v.signum() * (v != 0.0) as i32 as f64 } else { v };
                if v == 0.0 && win {
                    return None;
                }
                let top = fy(v);
                let (y, hh) = (top.min(base), (top - base).abs().max(0.5));
                let x = x0 + j as f32 * slot + (slot - bw) / 2.0;
                Some((v < 0.0, [x, y, bw, hh]))
            });
            let rect =
                |neg: bool, [x, y, w, h]: [f32; 4]| Prim::Rect { x, y, w, h, fill: Some(if neg { DOWN } else { color }), stroke: None, radius: 0.0 };
            // Keep each bar in vector output and leave bars spaced farther apart than the minimum
            // width (the gap between them would be lost). Unlike the full charts, which merge
            // narrow bars whatever the colour, translucent sparkline bars are exempt: merging
            // them would change how overlapping bars composite.
            if !merge_dense_bars || slot > MIN_BAR_PX || color[3] < 255 {
                out.extend(bars.map(|(neg, b)| rect(neg, b)));
            } else {
                // The slot is at most the minimum bar width, and bars are at least that wide, so
                // neighbouring bars touch or overlap: draw the bars of one sign that start in the
                // same pixel column as one rectangle. A missing value or win/loss zero that leaves
                // a hole wider than a bar ends the rectangle, so the hole stays empty.
                let mut open: [Option<[f32; 4]>; 2] = [None, None];
                for (neg, b) in bars {
                    let Some(cur) = open.get_mut(usize::from(neg)) else { continue };
                    match cur {
                        Some(e) if e[0].floor() == b[0].floor() && b[0] <= e[0] + e[2] + 1e-3 => {
                            let (top, bottom) = (e[1].min(b[1]), (e[1] + e[3]).max(b[1] + b[3]));
                            *e = [e[0], top, b[0] + b[2] - e[0], bottom - top];
                        }
                        _ => {
                            if let Some(done) = cur.replace(b) {
                                out.push(rect(neg, done));
                            }
                        }
                    }
                }
                for (neg, e) in [false, true].into_iter().zip(open) {
                    if let Some(e) = e {
                        out.push(rect(neg, e));
                    }
                }
            }
        }
    }
    finalize(out, w, h)
}
