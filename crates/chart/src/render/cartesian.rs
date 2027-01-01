use super::frame::{Bx, CatAxis, Labels, ValAxis, frame, frame_with_x2, on, value_range};
use super::lines::{FixedEdges, decimate_area, draw_markers, draw_runs_unit, marker_radius};
use super::trend::{draw_trend_labels, draw_trendlines, max_backward, max_forward, max_forward_slots, supports_trendline};
use super::{
    Chart, ChartAxis, ChartData, ChartKind, Ctx, Fmt, HAlign, LABEL_SIZE, MAX_LABELS, MAX_LINE_PTS, MAX_MARKERS, MAX_POINTS, MIN_BAR_PX,
    MarkerSymbol, Prim, Rgba, Scale, SeriesData, TEXT, VAlign, WHITE, clean, nice_scale_with, nice_step_for_span,
};

// ---------------------------------------------------------------- cartesian (column/bar/line/area/combo)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fam {
    Col,
    ColStack,
    Col100,
    Line,
    LineStack,
    Line100,
    Area,
    AreaStack,
    Area100,
}

/// Stack accumulator: (axis, family) key with positive and negative running sums.
type Stack = ((bool, Fam), Vec<f64>, Vec<f64>);

fn family(k: ChartKind) -> Fam {
    use ChartKind::*;
    match k {
        ColumnStacked | BarStacked => Fam::ColStack,
        ColumnStacked100 | BarStacked100 => Fam::Col100,
        Line | LineMarkers | Scatter | ScatterLines | Radar | Stock => Fam::Line,
        LineStacked => Fam::LineStack,
        LineStacked100 | LineStacked100Markers => Fam::Line100,
        Area => Fam::Area,
        AreaStacked => Fam::AreaStack,
        AreaStacked100 => Fam::Area100,
        _ => Fam::Col,
    }
}

/// Families stacked to 100%: each category's values are shares of its total.
fn is_100(f: Fam) -> bool {
    matches!(f, Fam::Col100 | Fam::Line100 | Fam::Area100)
}

fn is_col(f: Fam) -> bool {
    matches!(f, Fam::Col | Fam::ColStack | Fam::Col100)
}

fn is_line(f: Fam) -> bool {
    matches!(f, Fam::Line | Fam::LineStack | Fam::Line100)
}

/// Line kinds that draw a marker at each point.
fn has_markers(k: ChartKind) -> bool {
    matches!(k, ChartKind::LineMarkers | ChartKind::LineStacked100Markers)
}

fn in_unit(p: (f64, f64)) -> bool {
    p.0.is_finite() && p.1.is_finite() && (-1e-6..=1.0 + 1e-6).contains(&p.0) && (-1e-6..=1.0 + 1e-6).contains(&p.1)
}

fn unit_px(p: (f64, f64), plot: Bx) -> [f32; 2] {
    [plot.x + p.0 as f32 * plot.w, plot.bottom() - p.1 as f32 * plot.h]
}

/// Stroke widths for explicitly selected Excel chart styles.
fn line_style_width(style: u32) -> f32 {
    match style {
        1 => 3.0,
        9 => 5.0,
        _ => 2.25,
    }
}

/// Bars that fall into one pixel column, merged: extent along the category axis (`a0..=a1`, the
/// bars' start positions) and along the value axis (`lo..hi`).
struct BarRun {
    bucket: f32,
    a0: f32,
    a1: f32,
    lo: f32,
    hi: f32,
    /// More than one bar was merged.
    merged: bool,
}

impl BarRun {
    /// Starts a single-bar run at `pos` spanning `lo..hi`.
    fn new(pos: f32, lo: f32, hi: f32) -> Self {
        BarRun { bucket: pos.floor(), a0: pos, a1: pos, lo, hi, merged: false }
    }
    /// Whether `lo..hi` touches the run's value span; a disjoint bar would be joined by a filled gap.
    fn touches(&self, lo: f32, hi: f32) -> bool {
        lo <= self.hi && hi >= self.lo
    }
    /// Extends the merged run to cover `pos` and `lo..hi`.
    fn add(&mut self, pos: f32, lo: f32, hi: f32) {
        self.merged = true;
        self.a0 = self.a0.min(pos);
        self.a1 = self.a1.max(pos);
        self.lo = self.lo.min(lo);
        self.hi = self.hi.max(hi);
    }
    /// `band` is the part of the pixel column reserved for this series (`start`, `len`): in a
    /// clustered chart a merged run stays inside it, so the other series keep a visible strip.
    fn draw(&self, ctx: &mut Ctx, bw: f32, horizontal: bool, color: Rgba, band: Option<(f32, f32)>) {
        let (a0, along) = match band {
            Some((start, len)) if self.merged => (self.bucket + start, len),
            _ => (self.a0, self.a1 - self.a0 + bw),
        };
        if horizontal {
            ctx.rect(self.lo, a0, self.hi - self.lo, along, color, None);
        } else {
            ctx.rect(a0, self.lo, along, self.hi - self.lo, color, None);
        }
    }
}

/// Whether bars of width `bw` are merged per pixel column (never when they carry data labels).
fn merge_hairlines(bw: f32, labels_on: bool) -> bool {
    bw < MIN_BAR_PX && !labels_on
}

/// Draws the bars of one series: a rectangle each, or, for hairline bars, one merged [`BarRun`]
/// per pixel column.
struct BarSink {
    run: Option<BarRun>,
    bw: f32,
    horizontal: bool,
    color: Rgba,
    stroke: Option<(Rgba, f32)>,
    nslots: f32,
    k: f32,
}

impl BarSink {
    /// Creates a bar emitter for series slot `k` of `nslots`.
    fn new(bw: f32, horizontal: bool, color: Rgba, stroke: Option<(Rgba, f32)>, nslots: f32, k: f32) -> Self {
        BarSink { run: None, bw, horizontal, color, stroke, nslots, k }
    }
    /// Start of this series' slot along the category axis, for the category centered at `c`.
    fn pos(&self, c: f32) -> f32 {
        if self.horizontal { c + self.nslots * self.bw / 2.0 - (self.k + 1.0) * self.bw } else { c - self.nslots * self.bw / 2.0 + self.k * self.bw }
    }
    /// This series' strip of a pixel column (offset, length) when the columns hold several
    /// clustered series, in the direction the slots run.
    fn band(&self) -> Option<(f32, f32)> {
        (self.nslots > 1.0).then(|| {
            let idx = if self.horizontal { self.nslots - 1.0 - self.k } else { self.k };
            (idx / self.nslots, 1.0 / self.nslots)
        })
    }
    /// Draws the bar at category center `c` spanning `lo..lo + len` on the value axis, or, when
    /// `merge` is set, adds it to the current run.
    fn bar(&mut self, ctx: &mut Ctx, merge: bool, c: f32, lo: f32, len: f32) {
        let pos = self.pos(c);
        let band = self.band();
        if !merge {
            let (x, y, w, h) = if self.horizontal { (lo, pos, len, self.bw) } else { (pos, lo, self.bw, len) };
            // Omit the outline when a bar is no wider/taller than the stroke, so the inner fill never disappears.
            let stroke = self.stroke.filter(|(_, sw)| w > *sw && h > *sw);
            ctx.rect(x, y, w, h, self.color, stroke);
            return;
        }
        match &mut self.run {
            Some(m) if m.bucket == pos.floor() && m.touches(lo, lo + len) => m.add(pos, lo, lo + len),
            run => {
                if let Some(m) = run.replace(BarRun::new(pos, lo, lo + len)) {
                    m.draw(ctx, self.bw, self.horizontal, self.color, band);
                }
            }
        }
    }
    /// Flushes any pending hairline bar run at the end of the series.
    fn finish(self, ctx: &mut Ctx) {
        let band = self.band();
        if let Some(m) = self.run {
            m.draw(ctx, self.bw, self.horizontal, self.color, band);
        }
    }
}

fn series_spans(data: &ChartData, fams: &[Fam], sec: &[bool], ncat: usize) -> Vec<Vec<Option<(f64, f64)>>> {
    // Totals for 100% stacking, per axis and family (100% columns, lines and areas stack apart).
    let mut totals: Vec<((bool, Fam), Vec<f64>)> = Vec::new();
    for (i, s) in data.series.iter().enumerate() {
        let fam = fams.get(i).copied().unwrap_or(Fam::Col);
        if is_100(fam) {
            let key = (sec.get(i).copied().unwrap_or(false), fam);
            let p = match totals.iter().position(|(k, _)| *k == key) {
                Some(p) => p,
                None => {
                    totals.push((key, vec![0.0; ncat]));
                    totals.len() - 1
                }
            };
            for (j, v) in s.values.iter().take(ncat).enumerate() {
                if let (Some(v), Some(t)) = (v, totals.get_mut(p).and_then(|(_, t)| t.get_mut(j))) {
                    *t += v.abs();
                }
            }
        }
    }
    // A value's share of its category's total, for the 100% families.
    let share = |key: (bool, Fam), j: usize, v: f64| {
        let t = totals.iter().find(|(k, _)| *k == key).and_then(|(_, t)| t.get(j)).copied().unwrap_or(0.0);
        if t > 0.0 { v / t } else { 0.0 }
    };
    // Stack accumulators keyed by (axis, family): positive and negative running sums.
    let mut stacks: Vec<Stack> = Vec::new();
    let mut spans: Vec<Vec<Option<(f64, f64)>>> = Vec::with_capacity(data.series.len());
    for (i, s) in data.series.iter().enumerate() {
        let fam = fams.get(i).copied().unwrap_or(Fam::Col);
        let a = sec.get(i).copied().unwrap_or(false);
        let stacked = matches!(fam, Fam::ColStack | Fam::Col100 | Fam::LineStack | Fam::Line100 | Fam::AreaStack | Fam::Area100);
        let key = (a, fam);
        let si = if stacked {
            match stacks.iter().position(|(k, _, _)| *k == key) {
                Some(p) => Some(p),
                None => {
                    stacks.push((key, vec![0.0; ncat], vec![0.0; ncat]));
                    Some(stacks.len() - 1)
                }
            }
        } else {
            None
        };
        // A series without values has no spans: 255 empty series over 20,000 categories would
        // otherwise fill ~5 million entries.
        let n = if s.values.is_empty() { 0 } else { ncat };
        let mut row = Vec::with_capacity(n);
        for j in 0..n {
            let v = s.values.get(j).copied().flatten();
            let span = match (si.and_then(|p| stacks.get_mut(p)), fam) {
                (Some((_, pos, neg)), Fam::ColStack | Fam::Col100) => v.and_then(|v| {
                    let v = if fam == Fam::Col100 { share(key, j, v) } else { v };
                    let acc = if v >= 0.0 { pos.get_mut(j) } else { neg.get_mut(j) }?;
                    let base = *acc;
                    *acc += v;
                    Some((base, *acc))
                }),
                (Some((_, pos, _)), _) => {
                    let v = v.unwrap_or(0.0);
                    let v = if is_100(fam) { share(key, j, v) } else { v };
                    pos.get_mut(j).map(|acc| {
                        let base = *acc;
                        *acc = clean(*acc + v);
                        (base, *acc)
                    })
                }
                (None, _) => v.map(|v| (0.0, v)),
            };
            row.push(span);
        }
        spans.push(row);
    }

    spans
}

fn scale_percent(lo: f64, hi: f64, cfg: &ChartAxis) -> Scale {
    let default_min = if lo < -1e-9 { -1.0 } else { 0.0 };
    let default_max = if hi > 1e-9 || lo >= -1e-9 { 1.0 } else { 0.0 };
    if cfg.min.is_none() && cfg.max.is_none() && cfg.major_unit.is_none() {
        return Scale { min: default_min, max: default_max, step: 0.2 };
    }
    let fix_min = cfg.min.filter(|v| v.is_finite()).map(clean);
    let fix_max = cfg.max.filter(|v| v.is_finite()).map(clean);
    let fix_step = cfg.major_unit.filter(|v| v.is_finite() && *v > 0.0).map(clean);
    let (min, max) = match (fix_min, fix_max) {
        (Some(a), Some(b)) if a < b => (a, b),
        (Some(a), None) => {
            let hi = if a < default_max { default_max } else { a + crate::axis::fallback_delta(a, fix_step.or(Some(0.2))) };
            if hi.is_finite() && hi > a { (a, hi) } else { (default_min, default_max) }
        }
        (None, Some(b)) => {
            let lo = if default_min < b { default_min } else { b - crate::axis::fallback_delta(b, fix_step.or(Some(0.2))) };
            if lo.is_finite() && lo < b { (lo, b) } else { (default_min, default_max) }
        }
        _ => (default_min, default_max),
    };
    let step = fix_step.unwrap_or_else(|| nice_step_for_span(max - min));
    Scale { min, max, step }
}

fn axis_scales(
    chart: &Chart,
    data: &ChartData,
    fams: &[Fam],
    sec: &[bool],
    spans: &[Vec<Option<(f64, f64)>>],
    promoted_secondary: bool,
) -> Vec<(Scale, Fmt)> {
    // Axis scales.
    let mut axes: Vec<(Scale, Fmt)> = Vec::new();
    for axis in [false, true] {
        let members: Vec<usize> = (0..data.series.len()).filter(|i| sec.get(*i).copied().unwrap_or(false) == axis).collect();
        if members.is_empty() {
            continue;
        }
        let cfg = if axis || promoted_secondary { &chart.y2_axis } else { &chart.y_axis };
        let force_zero = members.iter().any(|i| fams.get(*i).is_some_and(|f| !is_line(*f)));
        let all100 = members.iter().all(|i| fams.get(*i).is_some_and(|f| is_100(*f)));
        let range = value_range(members.iter().flat_map(|i| {
            let line = fams.get(*i).is_some_and(|f| is_line(*f));
            // Lines contribute only their top value, bars both ends (no per-point `Vec`).
            spans.get(*i).into_iter().flatten().flatten().flat_map(move |(b, t)| [*b, *t].into_iter().skip(usize::from(line)))
        }));
        let (lo, hi) = range.unwrap_or((0.0, 0.0));
        let (scale, fmt) = if all100 {
            let code = cfg.num_fmt.as_deref().unwrap_or("0%");
            (scale_percent(lo, hi, cfg), Fmt::new(code))
        } else {
            let code = cfg
                .num_fmt
                .as_deref()
                .unwrap_or_else(|| members.first().and_then(|i| data.series.get(*i)).map(|s| s.number_format.as_str()).unwrap_or("General"));
            (nice_scale_with(lo, hi, force_zero, cfg), Fmt::new(code))
        };
        axes.push((scale, fmt));
        if !axis && sec.iter().all(|s| !s) {
            break;
        }
    }
    axes
}

fn column_slots(fams: &[Fam], sec: &[bool]) -> (Vec<usize>, f32) {
    // Column slots: each clustered series gets one, each stack group shares one.
    let mut slot_keys: Vec<(bool, Fam, usize)> = Vec::new();
    let mut slot_of = vec![0usize; fams.len()];
    for (i, f) in fams.iter().enumerate() {
        if !is_col(*f) {
            continue;
        }
        let a = sec.get(i).copied().unwrap_or(false);
        let key = if *f == Fam::Col { (a, *f, i) } else { (a, *f, usize::MAX) };
        let k = match slot_keys.iter().position(|k| *k == key) {
            Some(p) => p,
            None => {
                slot_keys.push(key);
                slot_keys.len() - 1
            }
        };
        if let Some(s) = slot_of.get_mut(i) {
            *s = k;
        }
    }
    (slot_of, slot_keys.len().max(1) as f32)
}

fn draw_bar_label(ctx: &mut Ctx, sink: &BarSink, stacked: bool, c: f32, (pb, pt): (f32, f32), v: f64, text: &str) {
    let lo = pb.min(pt);
    let len = (pb - pt).abs();
    let mid = (pb + pt) / 2.0;
    if sink.horizontal {
        let y = c + sink.nslots * sink.bw / 2.0 - (sink.k + 0.5) * sink.bw;
        if stacked {
            ctx.text(mid, y, text, LABEL_SIZE, on(sink.color), (HAlign::Center, VAlign::Middle));
        } else if v >= 0.0 {
            ctx.text(pb.max(pt) + 3.0, y, text, LABEL_SIZE, TEXT, (HAlign::Left, VAlign::Middle));
        } else {
            ctx.text(lo - 3.0, y, text, LABEL_SIZE, TEXT, (HAlign::Right, VAlign::Middle));
        }
    } else {
        let x = c - sink.nslots * sink.bw / 2.0 + (sink.k + 0.5) * sink.bw;
        if stacked {
            ctx.text(x, mid, text, LABEL_SIZE, on(sink.color), (HAlign::Center, VAlign::Middle));
        } else if v >= 0.0 {
            ctx.text(x, lo - 2.0, text, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
        } else {
            ctx.text(x, lo + len + 2.0, text, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Top));
        }
    }
}

fn axis_fixed_bounds(ax: &ChartAxis) -> (bool, bool) {
    let min = ax.min.filter(|v| v.is_finite());
    let max = ax.max.filter(|v| v.is_finite());
    match (min, max) {
        (Some(lo), Some(hi)) if lo >= hi => (false, false),
        (lo, hi) => (lo.is_some(), hi.is_some()),
    }
}

fn draw_line_series(
    ctx: &mut Ctx,
    chart: &Chart,
    s: &SeriesData,
    pts: &[Option<(f64, f64)>],
    plot: Bx,
    (kind, cw, fixed): (ChartKind, f32, FixedEdges),
    labels: Option<&Fmt>,
) {
    draw_runs_unit(ctx, pts, plot, s.color, line_style_width(chart.style), s.smooth, fixed);
    let show_markers = match s.marker.symbol {
        Some(MarkerSymbol::None) => false,
        Some(_) => true,
        None => has_markers(kind),
    };
    if show_markers && cw >= 3.0 {
        let symbol = s.marker.symbol.unwrap_or(MarkerSymbol::Auto);
        let r = marker_radius(s.marker);
        draw_markers(ctx, pts.iter().flatten().copied().filter(|p| in_unit(*p)).map(|p| unit_px(p, plot)), r, s.color, symbol);
    }
    if let Some(fmt) = labels {
        for (j, p) in pts.iter().enumerate() {
            if let (Some(p), Some(v)) = (p, s.values.get(j).copied().flatten())
                && in_unit(*p)
            {
                let q = unit_px(*p, plot);
                ctx.text(q[0], q[1] - 5.0, &fmt.format(v, None), LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
            }
        }
    }
}

/// Builds paired `(top, base)` pixel edges for an area series clipped to `[sc.min, sc.max]` by
/// inserting exact boundary-crossing vertices wherever the top or bottom edge straddles `sc.min`
/// or `sc.max`. Computes each crossing from the closer endpoint so extreme descending segments
/// (e.g. `[1e20, 0]` on `[0, 1]`) never drop crossings that round near `u = 1.0`, while keeping
/// paired x-coordinates (`top[i][0] == base[i][0]`) for `decimate_area` and `area_mesh`.
fn clipped_area_edges(raw: &[(f32, f64, f64)], sc: &Scale, vpos: &dyn Fn(f64, &Scale) -> f32) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let mut top: Vec<[f32; 2]> = Vec::with_capacity(raw.len() * 2);
    let mut base: Vec<[f32; 2]> = Vec::with_capacity(raw.len() * 2);
    let mut push_pair = |x: f32, b: f64, t: f64| {
        let pt = [x, vpos(t.clamp(sc.min, sc.max), sc)];
        let pb = [x, vpos(b.clamp(sc.min, sc.max), sc)];
        if top.last() == Some(&pt) && base.last() == Some(&pb) {
            return;
        }
        top.push(pt);
        base.push(pb);
    };
    let mut any_visible = false;
    for (idx, &(x0, b0, t0)) in raw.iter().enumerate() {
        if idx == 0 {
            push_pair(x0, b0, t0);
        }
        if b0.max(t0) > sc.min && b0.min(t0) < sc.max {
            any_visible = true;
        }
        let Some(&(x1, b1, t1)) = raw.get(idx + 1) else { continue };
        // `(u_sort, tie_sort, x, b, t)` for up to 4 straddling crossings per segment.
        let mut crossings: [(f64, f64, f32, f64, f64); 4] = [(0.0, 0.0, 0.0, 0.0, 0.0); 4];
        let mut n = 0usize;
        for (is_top, a, b) in [(true, t0, t1), (false, b0, b1)] {
            for bound in [sc.min, sc.max] {
                if !((a < bound && b > bound) || (a > bound && b < bound)) {
                    continue;
                }
                let from_start = (bound - a).abs() <= (bound - b).abs();
                let (u_sort, tie_sort, x, other) = if from_start {
                    let frac = ((bound - a) / (b - a)).clamp(0.0, 1.0);
                    let x = x0 + frac as f32 * (x1 - x0);
                    let other = if is_top { b0 + frac * (b1 - b0) } else { t0 + frac * (t1 - t0) };
                    (frac, frac, x, other)
                } else {
                    let v = ((bound - b) / (a - b)).clamp(0.0, 1.0);
                    let x = x1 + v as f32 * (x0 - x1);
                    let other = if is_top { b1 + v * (b0 - b1) } else { t1 + v * (t0 - t1) };
                    (1.0 - v, -v, x, other)
                };
                let (cb, ct) = if is_top { (other, bound) } else { (bound, other) };
                if let Some(slot) = crossings.get_mut(n) {
                    *slot = (u_sort, tie_sort, x, cb, ct);
                    n += 1;
                }
            }
        }
        let slice = &mut crossings[..n];
        slice.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.total_cmp(&y.1)));
        for &(_, _, x, cb, ct) in slice.iter() {
            if cb.max(ct) > sc.min && cb.min(ct) < sc.max {
                any_visible = true;
            }
            push_pair(x, cb, ct);
        }
        if b1.max(t1) > sc.min && b1.min(t1) < sc.max {
            any_visible = true;
        }
        push_pair(x1, b1, t1);
    }
    if !any_visible {
        return (Vec::new(), Vec::new());
    }
    (top, base)
}

/// Renders Cartesian column, bar, line, area, and combination charts.
///
/// Resolves series families and their axes, calculates stacking and
/// category positions, and draws the corresponding primitives.
/// Explicit chart style 9 adds white outlines to column and bar
/// rectangles, including stacked and 100%-stacked variants.
pub(super) fn cartesian(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, horizontal: bool) {
    // `render` has cut every series and the category list to the chart's point budget.
    let ncat = data.categories.len().max(data.series.iter().map(|s| s.values.len()).max().unwrap_or(0));
    if ncat == 0 {
        return;
    }
    let kinds: Vec<ChartKind> = data.series.iter().map(|s| if horizontal { chart.kind } else { s.kind }).collect();
    let fams: Vec<Fam> = kinds.iter().map(|k| family(*k)).collect();
    let any_primary = data.series.iter().any(|s| !s.secondary);
    let promoted_secondary = !any_primary && data.series.iter().any(|s| s.secondary);
    let sec: Vec<bool> = data.series.iter().map(|s| s.secondary && any_primary && !horizontal).collect();

    let spans = series_spans(data, &fams, &sec, ncat);

    let axes = axis_scales(chart, data, &fams, &sec, &spans, promoted_secondary);
    let Some((s1, f1)) = axes.first() else { return };
    let y1 = ValAxis { scale: *s1, fmt: f1 };
    let y2 = axes.get(1).map(|(s, f)| ValAxis { scale: *s, fmt: f });
    // A forward forecast on a category axis adds empty category slots after the data.
    let fwd = data
        .series
        .iter()
        .enumerate()
        .filter(|(i, _)| kinds.get(*i).is_some_and(|k| supports_trendline(*k)))
        .map(|(_, s)| max_forward(s))
        .fold(0.0, f64::max);
    let ncat_slots = ncat.saturating_add(fwd.min(max_forward_slots(ncat)).ceil() as usize).min(MAX_POINTS.max(ncat));
    // Forecast slots have no label; only the labels the axis draws are built.
    let labels = Labels::Cats { data, cats: ncat, slots: ncat_slots, tail: "" };
    // Outer levels cut to the slots (forecast slots stay in the last group: a missing entry
    // starts no group).
    let outer: Vec<&[String]> = data.category_levels.iter().map(|l| l.get(..ncat_slots).unwrap_or(l)).collect();
    let (area, table) = super::table::reserve(ctx, chart, data, area, ncat_slots);
    let category_axis = super::table::category_axis(&table, labels, &outer);
    let plot = frame(ctx, area, category_axis, &y1, y2.as_ref(), horizontal, chart.gridlines);
    if !plot.ok() {
        return;
    }
    let scale_of = |i: usize| -> Scale { if sec.get(i).copied().unwrap_or(false) { y2.as_ref().map(|a| a.scale).unwrap_or(*s1) } else { *s1 } };
    let cat_len = if horizontal { plot.h } else { plot.w };
    let cw = cat_len / ncat_slots as f32;
    let center = |j: usize| if horizontal { plot.bottom() - (j as f32 + 0.5) * cw } else { plot.x + (j as f32 + 0.5) * cw };
    let vpos = |v: f64, sc: &Scale| if horizontal { plot.x + sc.frac(v) * plot.w } else { plot.bottom() - sc.frac(v) * plot.h };

    let (slot_of, nslots) = column_slots(&fams, &sec);
    let bw = cw / (nslots + 1.5);
    let labels_on = chart.data_labels && ncat <= MAX_LABELS;
    // Area labels wait until every area is filled, so a later (stacked) area can't paint over them.
    let mut area_labels = Vec::new();

    // Areas first, then columns, then lines on top.
    for pass in 0..3 {
        for (i, s) in data.series.iter().enumerate() {
            let fam = fams.get(i).copied().unwrap_or(Fam::Col);
            let want = match pass {
                0 => matches!(fam, Fam::Area | Fam::AreaStack | Fam::Area100),
                1 => is_col(fam),
                _ => is_line(fam),
            };
            if !want {
                continue;
            }
            let sc = scale_of(i);
            let fmt = Fmt::new(&s.number_format);
            let row = match spans.get(i) {
                Some(r) => r,
                None => continue,
            };
            match pass {
                0 => {
                    let mut raw: Vec<(f32, f64, f64)> = Vec::with_capacity(ncat);
                    for (j, sp) in row.iter().enumerate() {
                        let (b, t) = sp.unwrap_or((0.0, 0.0));
                        let c = center(j);
                        raw.push((c, b, t));
                        // Source values (not stack totals), just above the top edge like the line labels.
                        if labels_on
                            && sp.is_some()
                            && t >= sc.min
                            && t <= sc.max
                            && let Some(v) = s.values.get(j).copied().flatten()
                        {
                            area_labels.push((c, vpos(t, &sc) - 5.0, fmt.format(v, None)));
                        }
                    }
                    if raw.len() == 1
                        && let Some(&(c, b, t)) = raw.first()
                    {
                        // A single point: give it some width.
                        raw = vec![(c - cw * 0.3, b, t), (c + cw * 0.3, b, t)];
                    }
                    let (top, base) = clipped_area_edges(&raw, &sc, &vpos);
                    let poly = decimate_area(top, base, MAX_LINE_PTS * 2);
                    if poly.len() >= 3 {
                        ctx.out.push(Prim::Polygon { pts: poly, fill: s.color, stroke: None });
                    }
                }
                1 => {
                    let k = slot_of.get(i).copied().unwrap_or(0) as f32;
                    // Hairline bars are merged per pixel column (their envelope is what shows).
                    let cull = merge_hairlines(bw, labels_on);
                    let stroke = (chart.style == 9).then_some((WHITE, 1.0));
                    let mut sink = BarSink::new(bw, horizontal, s.color, stroke, nslots, k);
                    for (j, sp) in row.iter().enumerate() {
                        let Some((b, t)) = sp else { continue };
                        if b.max(*t) < sc.min || b.min(*t) > sc.max {
                            continue;
                        }
                        let (cb, ct) = (b.clamp(sc.min, sc.max), t.clamp(sc.min, sc.max));
                        let (pb, pt) = (vpos(cb, &sc), vpos(ct, &sc));
                        let c = center(j);
                        let lo = pb.min(pt);
                        let len = (pb - pt).abs();
                        if len > 0.0 {
                            sink.bar(ctx, cull, c, lo, len);
                        }
                        if labels_on
                            && *t >= sc.min
                            && *t <= sc.max
                            && let Some(v) = s.values.get(j).copied().flatten()
                        {
                            draw_bar_label(ctx, &sink, fam != Fam::Col, c, (pb, pt), v, &fmt.format(v, None));
                        }
                    }
                    sink.finish(ctx);
                }
                _ => {
                    let pts: Vec<Option<(f64, f64)>> = row
                        .iter()
                        .enumerate()
                        .map(|(j, sp)| sp.and_then(|(_, t)| Some(((j as f64 + 0.5) / ncat_slots as f64, sc.frac_f64(t)?))))
                        .collect();
                    let k = kinds.get(i).copied().unwrap_or(ChartKind::Line);
                    let y_cfg = if sec.get(i).copied().unwrap_or(false) || promoted_secondary { &chart.y2_axis } else { &chart.y_axis };
                    let (y_min, y_max) = axis_fixed_bounds(y_cfg);
                    let fixed = FixedEdges { x_min: false, x_max: false, y_min, y_max };
                    draw_line_series(ctx, chart, s, &pts, plot, (k, cw, fixed), labels_on.then_some(&fmt));
                }
            }
        }
        for (x, y, t) in area_labels.drain(..) {
            ctx.text(x, y, &t, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
        }
    }
    // Trendlines on top: x is the category number 1..n.
    let mut trend_labels = Vec::new();
    for (i, s) in data.series.iter().enumerate() {
        if s.trendlines.is_empty() || !kinds.get(i).is_some_and(|k| supports_trendline(*k)) {
            continue;
        }
        let sc = scale_of(i);
        let pts: Vec<(f64, f64)> = s.values.iter().take(ncat).enumerate().filter_map(|(j, v)| v.map(|v| ((j + 1) as f64, v))).collect();
        let frac = |x: f64, y: f64| ((x - 0.5) / ncat_slots as f64, (y - sc.min) / (sc.max - sc.min));
        let px = |(fx, fy): (f64, f64)| {
            if horizontal {
                [plot.x + fy as f32 * plot.w, plot.bottom() - fx as f32 * plot.h]
            } else {
                [plot.x + fx as f32 * plot.w, plot.bottom() - fy as f32 * plot.h]
            }
        };
        draw_trendlines(ctx, s, &pts, &frac, &px, &mut trend_labels, (0.5, ncat_slots as f64 + 0.5));
    }
    draw_trend_labels(ctx, plot, &trend_labels);
    super::table::draw(ctx, chart, data, plot, table.as_ref());
}

// ---------------------------------------------------------------- scatter & bubble

pub(super) fn scatter(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let pts_of = |s: &SeriesData| -> Vec<Option<(f64, f64)>> {
        s.values
            .iter()
            .enumerate()
            .map(|(j, v)| {
                let x = match &s.x {
                    Some(xs) => xs.get(j).copied().flatten(),
                    None => Some((j + 1) as f64),
                };
                match (x, v) {
                    (Some(x), Some(y)) => Some((x, *y)),
                    _ => None,
                }
            })
            .collect()
    };
    let all: Vec<Vec<Option<(f64, f64)>>> = data.series.iter().map(pts_of).collect();
    let Some(sc) = scatter_scales(chart, data, &all) else { return };
    let x2_axis = sc.x2_pair.as_ref().map(|(s, f)| ValAxis { scale: *s, fmt: f });
    let y2_axis = sc.y2_pair.as_ref().map(|(s, f)| ValAxis { scale: *s, fmt: f });
    let plot = frame_with_x2(
        ctx,
        area,
        CatAxis::Numeric(sc.xs1, &sc.fx),
        x2_axis.as_ref(),
        (&ValAxis { scale: sc.ys1, fmt: &sc.fy1 }, y2_axis.as_ref()),
        false,
        chart.gridlines,
    );
    if !plot.ok() {
        return;
    }
    let x_scale_of = |i: usize| if sc.sec.get(i).copied().unwrap_or(false) { sc.x2_pair.as_ref().map_or(sc.xs1, |(s, _)| *s) } else { sc.xs1 };
    let y_scale_of = |i: usize| if sc.sec.get(i).copied().unwrap_or(false) { sc.y2_pair.as_ref().map_or(sc.ys1, |(s, _)| *s) } else { sc.ys1 };
    let bubble = chart.kind == ChartKind::Bubble;
    let rmax = plot.w.min(plot.h) * 0.12;
    for (i, (s, pts)) in data.series.iter().zip(&all).enumerate() {
        let is_sec = sc.sec.get(i).copied().unwrap_or(false);
        let xs = x_scale_of(i);
        let ys = y_scale_of(i);
        let to_unit = |(x, y): (f64, f64)| -> Option<(f64, f64)> { Some((xs.frac_f64(x)?, ys.frac_f64(y)?)) };
        let unit: Vec<Option<(f64, f64)>> = pts.iter().map(|p| p.and_then(to_unit)).collect();
        if bubble {
            let sizes = s.sizes.as_deref().unwrap_or(&[]);
            let smax = sizes.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
            let mut bubbles: Vec<([f32; 2], f64)> = unit
                .iter()
                .enumerate()
                .filter_map(|(j, p)| {
                    let sz = if sizes.is_empty() { Some(1.0) } else { sizes.get(j).copied().flatten() };
                    match (p, sz) {
                        (Some(p), Some(sz)) if sz > 0.0 && in_unit(*p) => Some((unit_px(*p, plot), sz)),
                        _ => None,
                    }
                })
                .take(MAX_MARKERS)
                .collect();
            bubbles.sort_by(|a, b| b.1.total_cmp(&a.1));
            let smax = if sizes.is_empty() { 1.0 } else { smax };
            let fill = [s.color[0], s.color[1], s.color[2], 0xC0];
            for (p, sz) in bubbles {
                let r = ((sz / smax).sqrt() as f32 * rmax).max(1.0);
                ctx.out.push(Prim::Circle { cx: p[0], cy: p[1], r, fill: Some(fill), stroke: Some((WHITE, 0.75)) });
            }
        } else {
            let lines = s.kind == ChartKind::ScatterLines;
            if lines {
                let x_cfg = if (is_sec && sc.x2_pair.is_some()) || (sc.promoted_secondary && (chart.show_x2_axis || !chart.x2_axis.is_default())) {
                    &chart.x2_axis
                } else {
                    &chart.x_axis
                };
                let y_cfg = if is_sec || sc.promoted_secondary { &chart.y2_axis } else { &chart.y_axis };
                let (x_min, x_max) = axis_fixed_bounds(x_cfg);
                let (y_min, y_max) = axis_fixed_bounds(y_cfg);
                let fixed = FixedEdges { x_min, x_max, y_min, y_max };
                draw_runs_unit(ctx, &unit, plot, s.color, 2.0, s.smooth, fixed);
            }
            let explicit_marker = s.marker.symbol.is_some() || s.marker.size.is_some();
            let show_markers = s.marker.symbol != Some(MarkerSymbol::None)
                && (!lines || explicit_marker || unit.iter().flatten().filter(|p| in_unit(**p)).count() <= 500);
            if show_markers {
                let symbol = s.marker.symbol.unwrap_or(MarkerSymbol::Auto);
                let r = marker_radius(s.marker);
                draw_markers(ctx, unit.iter().flatten().copied().filter(|p| in_unit(*p)).map(|p| unit_px(p, plot)), r, s.color, symbol);
            }
        }
        if chart.data_labels && pts.len() <= MAX_LABELS {
            let dfmt = Fmt::new(&s.number_format);
            for (p, raw) in unit.iter().zip(pts) {
                if let (Some(p), Some((_, y))) = (p, raw)
                    && in_unit(*p)
                {
                    let q = unit_px(*p, plot);
                    ctx.text(q[0], q[1] - 6.0, &dfmt.format(*y, None), LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
                }
            }
        }
    }
    let mut trend_labels = Vec::new();
    for (i, (s, pts)) in data.series.iter().zip(&all).enumerate() {
        if s.trendlines.is_empty() {
            continue;
        }
        let xs = x_scale_of(i);
        let ys = y_scale_of(i);
        let pts: Vec<(f64, f64)> = pts.iter().flatten().copied().collect();
        let frac = |x: f64, y: f64| ((x - xs.min) / (xs.max - xs.min), (y - ys.min) / (ys.max - ys.min));
        let px = |(fx, fy): (f64, f64)| [plot.x + fx as f32 * plot.w, plot.bottom() - fy as f32 * plot.h];
        draw_trendlines(ctx, s, &pts, &frac, &px, &mut trend_labels, (xs.min, xs.max));
    }
    draw_trend_labels(ctx, plot, &trend_labels);
}

struct ScatterScales {
    sec: Vec<bool>,
    promoted_secondary: bool,
    xs1: Scale,
    x2_pair: Option<(Scale, Fmt)>,
    ys1: Scale,
    y2_pair: Option<(Scale, Fmt)>,
    fx: Fmt,
    fy1: Fmt,
}

fn scatter_scales(chart: &Chart, data: &ChartData, all: &[Vec<Option<(f64, f64)>>]) -> Option<ScatterScales> {
    let any_primary = data.series.iter().any(|s| !s.secondary);
    let promoted_secondary = !any_primary && data.series.iter().any(|s| s.secondary);
    let sec: Vec<bool> = data.series.iter().map(|s| s.secondary && any_primary).collect();
    let has_sec = sec.iter().any(|&b| b);
    let split_x = has_sec && (chart.show_x2_axis || !chart.x2_axis.is_default());
    let x_range_for = |want_sec: Option<bool>| {
        let matches = |i: usize| want_sec.is_none_or(|w| sec.get(i).copied().unwrap_or(false) == w);
        let (mut xlo, mut xhi) =
            value_range(all.iter().enumerate().filter(|(i, _)| matches(*i)).flat_map(|(_, pts)| pts.iter().flatten().map(|p| p.0)))?;
        for (i, (s, pts)) in data.series.iter().zip(all).enumerate() {
            if matches(i)
                && let Some((lo, hi)) = value_range(pts.iter().flatten().map(|p| p.0)).filter(|_| !s.trendlines.is_empty())
            {
                xlo = xlo.min(lo - max_backward(s));
                xhi = xhi.max(hi + max_forward(s));
            }
        }
        Some((xlo, xhi))
    };
    let y_range_for = |want_sec: bool| {
        value_range(
            all.iter()
                .enumerate()
                .filter(|(i, _)| sec.get(*i).copied().unwrap_or(false) == want_sec)
                .flat_map(|(_, pts)| pts.iter().flatten().map(|p| p.1)),
        )
    };
    let (xlo1, xhi1) = if split_x { x_range_for(Some(false)).or_else(|| x_range_for(Some(true)))? } else { x_range_for(None)? };
    let (ylo1, yhi1) = y_range_for(false).or_else(|| y_range_for(true))?;
    let x1_cfg = if promoted_secondary && (chart.show_x2_axis || !chart.x2_axis.is_default()) { &chart.x2_axis } else { &chart.x_axis };
    let y1_cfg = if promoted_secondary { &chart.y2_axis } else { &chart.y_axis };
    let xs1 = nice_scale_with(xlo1, xhi1, false, x1_cfg);
    let ys1 = nice_scale_with(ylo1, yhi1, false, y1_cfg);
    let fx = Fmt::new(x1_cfg.num_fmt.as_deref().unwrap_or("General"));
    let first_fmt = |want_sec: bool| {
        data.series
            .iter()
            .enumerate()
            .find(|(i, _)| sec.get(*i).copied().unwrap_or(false) == want_sec)
            .map(|(_, s)| s.number_format.as_str())
            .unwrap_or("General")
    };
    let fy1 = Fmt::new(y1_cfg.num_fmt.as_deref().unwrap_or_else(|| first_fmt(false)));
    let x2_pair = if split_x {
        x_range_for(Some(true)).map(|(xlo2, xhi2)| {
            let xs2 = nice_scale_with(xlo2, xhi2, false, &chart.x2_axis);
            let fx2 = Fmt::new(chart.x2_axis.num_fmt.as_deref().unwrap_or("General"));
            (xs2, fx2)
        })
    } else {
        None
    };
    let y2_pair = if has_sec {
        y_range_for(true).map(|(ylo2, yhi2)| {
            let ys2 = nice_scale_with(ylo2, yhi2, false, &chart.y2_axis);
            let fy2 = Fmt::new(chart.y2_axis.num_fmt.as_deref().unwrap_or_else(|| first_fmt(true)));
            (ys2, fy2)
        })
    } else {
        None
    };
    Some(ScatterScales { sec, promoted_secondary, xs1, x2_pair, ys1, y2_pair, fx, fy1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_series_get_no_span_entries() {
        let empty = SeriesData::default();
        let full = SeriesData { values: vec![Some(1.0); 3], ..SeriesData::default() };
        let data = ChartData { series: vec![empty.clone(), full, empty], ..ChartData::default() };
        let fams = [Fam::Col; 3];
        let spans = series_spans(&data, &fams, &[false; 3], 20_000);
        assert_eq!(spans.iter().map(Vec::len).collect::<Vec<_>>(), [0, 20_000, 0]);
    }
}
