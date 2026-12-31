use std::collections::HashMap;

use super::frame::{Bx, CatAxis, Labels, ValAxis, frame, on, value_range};
use super::legend::{cat_label, pareto_line_color, point_color};
use super::lines::decimate;
use super::{
    AXIS, Chart, ChartData, Ctx, DOWN, Fmt, GRID, HAlign, LABEL_SIZE, MAX_LABELS, MAX_LINE_PTS, MAX_MARKERS, MAX_SERIES, MAX_WEDGES, Prim,
    QuartileMethod, Rgba, STOCK, Scale, SeriesData, TAU, TEXT, UP, VAlign, WHITE, clean, nice_scale,
};

// ---------------------------------------------------------------- per-pixel merging

/// Shapes of one style merged within one pixel column (or row): the first shape's own geometry,
/// drawn unchanged when nothing joined it, and the extent of all of them along the category axis
/// (`a0..=a1`, the shapes' start positions) and across it (`lo..hi`).
#[derive(Clone, Copy)]
struct Run {
    first: [f32; 4],
    a0: f32,
    a1: f32,
    lo: f32,
    hi: f32,
    /// More than one shape was merged.
    merged: bool,
}

impl Run {
    /// A rectangle `len` long along the category axis: the first one as it was, or the merged
    /// extent. `horizontal` runs the category axis down the chart (a funnel's rows).
    fn rect(&self, ctx: &mut Ctx, len: f32, horizontal: bool, fill: Rgba, stroke: Option<(Rgba, f32)>) {
        let [x, y, w, h] = self.first;
        if !self.merged {
            ctx.rect(x, y, w, h, fill, stroke);
        } else if horizontal {
            ctx.rect(self.lo, self.a0, self.hi - self.lo, self.a1 - self.a0 + len, fill, stroke);
        } else {
            ctx.rect(self.a0, self.lo, self.a1 - self.a0 + len, self.hi - self.lo, fill, stroke);
        }
    }
}

/// Per-pixel merging for charts that draw one shape per category and style (a colour, a candle
/// body, a close tick). With `merge` off (categories at least a pixel apart) every shape is drawn
/// at once, exactly as given. With it on, a shape in the current pixel column joins a run of its
/// style whose span across the axis it touches (and joins the runs it bridges), or starts a new one (a disjoint shape would be
/// joined by a filled gap); the runs are drawn when the column changes, and every data label
/// only after the last run, so no merged run, of any column, covers a label.
struct PixelRuns<const N: usize> {
    merge: bool,
    /// Physical pixels per chart unit: the pixel columns are `1 / scale` units wide.
    scale: f32,
    column: f32,
    runs: [Vec<Run>; N],
    labels: Vec<(f32, f32, String, VAlign)>,
}

#[cfg(test)]
thread_local! {
    /// Turns per-pixel merging off, so tests can compare merged output with the shapes it replaces.
    pub(crate) static UNMERGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl<const N: usize> PixelRuns<N> {
    fn new(ctx: &Ctx, spacing: f32) -> Self {
        let scale = Some(ctx.m.pixels_per_unit()).filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
        let merge = spacing * scale < 1.0 && ctx.m.merge_subpixel_marks();
        #[cfg(test)]
        let merge = merge && !UNMERGED.with(std::cell::Cell::get);
        PixelRuns { merge, scale, column: f32::NAN, runs: std::array::from_fn(|_| Vec::new()), labels: Vec::new() }
    }
    /// Moves on to the category at `pos` along the axis; a new pixel column draws its runs.
    fn at(&mut self, ctx: &mut Ctx, pos: f32, draw: &impl Fn(&mut Ctx, usize, &Run)) {
        self.at_with(ctx, pos, &|ctx, runs| Self::draw_runs(ctx, runs, draw));
    }
    /// Moves on to the category at `pos` along the axis, flushing a finished pixel column with `flush`.
    fn at_with(&mut self, ctx: &mut Ctx, pos: f32, flush: &impl Fn(&mut Ctx, &mut [Vec<Run>; N])) {
        let column = (pos * self.scale).floor();
        if self.merge && column != self.column {
            flush(ctx, &mut self.runs);
            self.column = column;
        }
    }
    /// Adds a shape of `style` starting at `a` along the axis and spanning `lo..hi` across it;
    /// `first` is the shape's own geometry for `draw`.
    fn add(&mut self, ctx: &mut Ctx, style: usize, first: [f32; 4], (a, lo, hi): (f32, f32, f32), draw: &impl Fn(&mut Ctx, usize, &Run)) {
        let run = Run { first, a0: a, a1: a, lo, hi, merged: false };
        if !self.merge {
            draw(ctx, style, &run);
            return;
        }
        let Some(runs) = self.runs.get_mut(style) else { return };
        // The runs of a style are disjoint and sorted across the axis: the ones the shape touches
        // are found by bisection, and a shape that bridges several joins them into one.
        let idx = runs.partition_point(|r| r.hi < lo);
        let touched = runs.get(idx..).map_or(0, |rest| rest.iter().take_while(|r| r.lo <= hi).count());
        if touched == 0 {
            runs.insert(idx, run);
            return;
        }
        let mut joined = Run { merged: true, ..run };
        for r in runs.drain(idx..idx + touched) {
            joined.a0 = joined.a0.min(r.a0);
            joined.a1 = joined.a1.max(r.a1);
            joined.lo = joined.lo.min(r.lo);
            joined.hi = joined.hi.max(r.hi);
        }
        runs.insert(idx, joined);
    }
    /// A data label centred at `x`, `y`: drawn at once, or with merging on kept until `finish`,
    /// after every run.
    fn label(&mut self, ctx: &mut Ctx, (x, y): (f32, f32), text: String, valign: VAlign) {
        if self.merge {
            self.labels.push((x, y, text, valign));
        } else {
            ctx.text(x, y, &text, LABEL_SIZE, TEXT, (HAlign::Center, valign));
        }
    }
    /// Draws the pending runs of the current pixel column in style order.
    fn draw_runs(ctx: &mut Ctx, runs: &mut [Vec<Run>; N], draw: &impl Fn(&mut Ctx, usize, &Run)) {
        for (style, runs) in runs.iter_mut().enumerate() {
            for r in runs.drain(..) {
                draw(ctx, style, &r);
            }
        }
    }
    /// Draws the last column's runs, then every kept label.
    fn finish(&mut self, ctx: &mut Ctx, draw: &impl Fn(&mut Ctx, usize, &Run)) {
        self.finish_with(ctx, &|ctx, runs| Self::draw_runs(ctx, runs, draw));
    }
    /// Flushes the last column with `flush`, then draws every kept label.
    fn finish_with(&mut self, ctx: &mut Ctx, flush: &impl Fn(&mut Ctx, &mut [Vec<Run>; N])) {
        if self.merge {
            flush(ctx, &mut self.runs);
        }
        for (x, y, t, valign) in self.labels.drain(..) {
            ctx.text(x, y, &t, LABEL_SIZE, TEXT, (HAlign::Center, valign));
        }
    }
}

// ---------------------------------------------------------------- histogram

/// Histogram bins for `vals`: right-inclusive labels and counts, as Excel's histogram and the
/// numeric-only form of a Pareto chart use.
fn histogram_bins(vals: &[f64], f: &Fmt) -> Option<(Vec<String>, Vec<usize>)> {
    let (lo, hi) = value_range(vals.iter().copied())?;
    let n = vals.len();
    let span = hi - lo;
    let mut bins = ((n as f64).sqrt().ceil() as usize).clamp(1, 100);
    if !(span.is_finite() && span > 0.0) {
        bins = 1;
    }
    let width = if bins == 1 && span.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) { 1.0 } else { span / bins as f64 };
    // Upper edge of each bin, exactly as shown in the labels below. Bins are right-inclusive (the first is closed on both sides), so a value
    // equal to an edge belongs to the bin that ends there.
    let edges: Vec<f64> = (0..bins).map(|b| if b + 1 == bins { hi.max(lo + b as f64 * width) } else { lo + (b + 1) as f64 * width }).collect();
    let mut counts = vec![0usize; bins];
    for v in vals {
        let b = edges.partition_point(|e| e < v).min(bins - 1);
        if let Some(c) = counts.get_mut(b) {
            *c += 1;
        }
    }
    let labels: Vec<String> = (0..bins)
        .map(|b| {
            let a = lo + b as f64 * width;
            let e = edges.get(b).copied().unwrap_or(a);
            let open = if b == 0 { '[' } else { '(' };
            format!("{open}{}, {}]", f.format(a, Some(width / 10.0)), f.format(e, Some(width / 10.0)))
        })
        .collect();
    Some((labels, counts))
}

pub(super) fn histogram(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let vals: Vec<f64> = s.values.iter().flatten().copied().collect();
    let f = Fmt::new(&s.number_format);
    let Some((labels, counts)) = histogram_bins(&vals, &f) else { return };
    let bins = counts.len();
    let maxc = counts.iter().copied().max().unwrap_or(0) as f64;
    let ys = nice_scale(0.0, maxc, true);
    let fc = Fmt::new("General");
    let plot = frame(ctx, area, CatAxis::Labels(Labels::List(&labels), &[]), &ValAxis { scale: ys, fmt: &fc }, None, false, chart.gridlines);
    if !plot.ok() {
        return;
    }
    let cw = plot.w / bins as f32;
    for (b, c) in counts.iter().enumerate() {
        let top = plot.bottom() - ys.frac(*c as f64) * plot.h;
        let x = plot.x + b as f32 * cw;
        ctx.rect(x, top, cw, plot.bottom() - top, s.color, Some((WHITE, 0.75)));
        if chart.data_labels {
            ctx.text(x + cw / 2.0, top - 2.0, &c.to_string(), LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
        }
    }
}

// ---------------------------------------------------------------- pareto

/// Sorted columns and a cumulative-percentage line on a secondary 0–100% axis.
pub(super) fn pareto(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let f = Fmt::new(&s.number_format);
    // With no category range Excel charts a Pareto's numbers in histogram bins (the Pareto page:
    // "If you select two columns of numbers ... Excel charts your data in bins").
    let binned = chart.series.first().is_some_and(|x| x.categories.is_none());
    let (labels, vals): (Vec<String>, Vec<f64>) = if binned {
        let raw: Vec<f64> = s.values.iter().flatten().copied().collect();
        let Some((labels, counts)) = histogram_bins(&raw, &f) else { return };
        let mut items: Vec<(String, f64)> = labels.into_iter().zip(counts.into_iter().map(|c| c as f64)).collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1));
        items.into_iter().unzip()
    } else {
        let n = data.categories.len().max(s.values.len());
        if n == 0 {
            return;
        }
        // Excel groups equal categories and sums their values before sorting (the Pareto doc's
        // "groups the same categories and sums the corresponding numbers").
        let mut groups: Vec<(String, f64)> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for j in 0..n {
            let label = cat_label(data, j);
            let v = s.values.get(j).copied().flatten().unwrap_or(0.0);
            match index.get(label.as_ref()) {
                Some(&i) => {
                    if let Some(g) = groups.get_mut(i) {
                        g.1 += v;
                    }
                }
                None => {
                    let label = label.into_owned();
                    index.insert(label.clone(), groups.len());
                    groups.push((label, v));
                }
            }
        }
        // Largest first; a stable sort keeps first-appearance order for equal sums.
        groups.sort_by(|a, b| b.1.total_cmp(&a.1));
        groups.into_iter().unzip()
    };
    let n = labels.len();
    if n == 0 {
        return;
    }
    let hi = vals.iter().copied().fold(0.0f64, f64::max);
    let lo = vals.iter().copied().fold(0.0f64, f64::min);
    let ys = nice_scale(lo, hi, true);
    let pct = Fmt::new("0%");
    let value_fmt = if binned { Fmt::new("General") } else { Fmt::new(&s.number_format) };
    // A cumulative percentage axis is fixed at 0–100%: Excel shows it that way, and the line
    // below maps each cumulative share straight onto the plot height.
    let ys2 = Scale { min: 0.0, max: 1.0, step: 0.2 };
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(Labels::List(&labels), &[]),
        &ValAxis { scale: ys, fmt: &value_fmt },
        Some(&ValAxis { scale: ys2, fmt: &pct }),
        false,
        chart.gridlines,
    );
    if !plot.ok() {
        return;
    }
    let total: f64 = vals.iter().copied().sum();
    // A cumulative percentage is only meaningful when every category is nonnegative. The binned
    // path counts values, so its counts always are.
    let cumulative = total.is_finite() && total != 0.0 && (binned || vals.iter().all(|v| *v >= 0.0));
    let cw = plot.w / n as f32;
    let bw = (cw * 0.72).clamp(1.0, 120.0);
    let y0 = plot.bottom() - ys.frac(0.0) * plot.h;
    let mut pts = Vec::with_capacity(n);
    let mut cum = 0.0;
    // Columns closer than a pixel are merged per pixel column (every one touches the zero line, rising from it or hanging below it).
    let mut runs = PixelRuns::<1>::new(ctx, cw);
    let draw = |ctx: &mut Ctx, _: usize, r: &Run| r.rect(ctx, bw, false, s.color, None);
    for (j, v) in vals.iter().enumerate() {
        let x = plot.x + (j as f32 + 0.5) * cw;
        let yv = plot.bottom() - ys.frac(*v) * plot.h;
        let (left, top, h) = (x - bw / 2.0, yv.min(y0), (y0 - yv).abs().max(0.5));
        runs.at(ctx, x, &draw);
        runs.add(ctx, 0, [left, top, bw, h], (left, top, top + h), &draw);
        if chart.data_labels && n <= MAX_LABELS {
            let t = value_fmt.format(*v, None);
            if *v >= 0.0 {
                runs.label(ctx, (x, yv.min(y0) - 2.0), t, VAlign::Bottom);
            } else {
                runs.label(ctx, (x, yv.max(y0) + 2.0), t, VAlign::Top);
            }
        }
        if cumulative {
            cum += *v;
            let frac = (cum / total).clamp(0.0, 1.0) as f32;
            pts.push([x, plot.bottom() - frac * plot.h]);
        }
    }
    runs.finish(ctx, &draw);
    if pts.len() >= 2 {
        let color = pareto_line_color(data);
        // Keep the line and markers bounded on category-heavy charts, as the other renderers do.
        let markers: Vec<[f32; 2]> = if cw >= 3.0 { pts.iter().take(MAX_MARKERS).copied().collect() } else { Vec::new() };
        ctx.line(decimate(pts, MAX_LINE_PTS), color, 1.5);
        for p in markers {
            ctx.out.push(Prim::Circle { cx: p[0], cy: p[1], r: 2.0, fill: Some(color), stroke: Some((WHITE, 0.75)) });
        }
    }
}

// ---------------------------------------------------------------- waterfall

/// Draws one vertical band `lo..lo + h` covered by both an `UP` and a `DOWN` run in the same
/// pixel column, splitting their shared horizontal extent into adjacent halves when they overlap.
fn draw_waterfall_pair(ctx: &mut Ctx, lo: f32, h: f32, u: &Run, d: &Run, bw: f32) {
    let (ux0, ux1) = (u.a0, u.a1 + bw);
    let (dx0, dx1) = (d.a0, d.a1 + bw);
    if ux1 <= dx0 || dx1 <= ux0 {
        let (first, second) =
            if ux0 <= dx0 { ((ux0, ux1 - ux0, UP), (dx0, dx1 - dx0, DOWN)) } else { ((dx0, dx1 - dx0, DOWN), (ux0, ux1 - ux0, UP)) };
        ctx.rect(first.0, lo, first.1, h, first.2, None);
        ctx.rect(second.0, lo, second.1, h, second.2, None);
        return;
    }
    let x0 = ux0.min(dx0);
    let x1 = ux1.max(dx1);
    let mid = x0 + (x1 - x0) * 0.5;
    let (first_col, second_col) = if u.a1 <= d.a1 { (UP, DOWN) } else { (DOWN, UP) };
    ctx.rect(x0, lo, mid - x0, h, first_col, None);
    ctx.rect(mid, lo, x1 - mid, h, second_col, None);
}

/// Sweeps sorted, disjoint vertical `UP` and `DOWN` runs of one pixel column together.
/// Non-overlapping vertical bands keep their full horizontal run; bands where both directions
/// overlap in x and y are split by [`draw_waterfall_pair`].
fn sweep_waterfall_runs(ctx: &mut Ctx, up: &[Run], down: &[Run], bw: f32) {
    let (mut ui, mut di) = (0usize, 0usize);
    let mut cur = f32::NEG_INFINITY;
    loop {
        while up.get(ui).is_some_and(|r| !(r.hi > cur && r.lo.is_finite() && r.hi.is_finite())) {
            ui += 1;
        }
        while down.get(di).is_some_and(|r| !(r.hi > cur && r.lo.is_finite() && r.hi.is_finite())) {
            di += 1;
        }
        let (ru, rd) = (up.get(ui), down.get(di));
        let lo = match (ru, rd) {
            (Some(u), Some(d)) => u.lo.max(cur).min(d.lo.max(cur)),
            (Some(u), None) => u.lo.max(cur),
            (None, Some(d)) => d.lo.max(cur),
            (None, None) => break,
        };
        let u_act = ru.filter(|r| r.lo <= lo);
        let d_act = rd.filter(|r| r.lo <= lo);
        let hi = match (u_act, d_act) {
            (Some(u), Some(d)) => u.hi.min(d.hi),
            (Some(u), None) => rd.map_or(u.hi, |d| u.hi.min(d.lo)),
            (None, Some(d)) => ru.map_or(d.hi, |u| d.hi.min(u.lo)),
            (None, None) => break,
        };
        if hi > lo {
            let h = hi - lo;
            match (u_act, d_act) {
                (Some(u), None) => ctx.rect(u.a0, lo, u.a1 - u.a0 + bw, h, UP, None),
                (None, Some(d)) => ctx.rect(d.a0, lo, d.a1 - d.a0 + bw, h, DOWN, None),
                (Some(u), Some(d)) => draw_waterfall_pair(ctx, lo, h, u, d, bw),
                (None, None) => {}
            }
        }
        cur = hi;
    }
}

/// Draws one pixel column of merged waterfall runs so overlapping rising (`UP`) and falling
/// (`DOWN`) spans sit side by side instead of one covering the other.
fn flush_waterfall_runs(ctx: &mut Ctx, runs: &mut [Vec<Run>; 3], bw: f32, total_color: Rgba) {
    let [total, up, down] = runs;
    if up.is_empty() || down.is_empty() {
        for r in up.drain(..) {
            r.rect(ctx, bw, false, UP, None);
        }
        for r in down.drain(..) {
            r.rect(ctx, bw, false, DOWN, None);
        }
    } else {
        let span =
            |list: &[Run]| -> (f32, f32) { list.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(x0, x1), r| (x0.min(r.a0), x1.max(r.a1 + bw))) };
        let (ux0, ux1) = span(up);
        let (dx0, dx1) = span(down);
        if ux1 <= dx0 || dx1 <= ux0 {
            let (first, second) =
                if ux0 <= dx0 { ((up.as_slice(), UP), (down.as_slice(), DOWN)) } else { ((down.as_slice(), DOWN), (up.as_slice(), UP)) };
            for (list, fill) in [first, second] {
                for r in list {
                    r.rect(ctx, bw, false, fill, None);
                }
            }
        } else {
            sweep_waterfall_runs(ctx, up, down, bw);
        }
        up.clear();
        down.clear();
    }
    for r in total.drain(..) {
        r.rect(ctx, bw, false, total_color, None);
    }
}

pub(super) fn waterfall(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let cats = data.categories.len().max(s.values.len());
    if cats == 0 {
        return;
    }
    // The last category is the total when its name says so; otherwise a "Total" column is added.
    let last_total = cat_label(data, cats - 1).to_lowercase().contains("total");
    let ncat = if last_total { cats } else { cats + 1 };
    let labels = Labels::Cats { data, cats, slots: ncat, tail: "Total" };
    let vals: Vec<f64> = (0..ncat).map(|j| s.values.get(j).filter(|_| j < cats).copied().flatten().unwrap_or(0.0)).collect();
    let mut bars = Vec::with_capacity(ncat);
    let mut cum = 0.0f64;
    for (j, v) in vals.iter().enumerate() {
        if j + 1 == ncat {
            let total = if last_total && j + 1 == ncat && *v != 0.0 { *v } else { cum };
            bars.push((0.0, total, 0u8));
            cum = total;
        } else {
            let top = clean(cum + v);
            bars.push((cum, top, if *v >= 0.0 { 1 } else { 2 }));
            cum = top;
        }
    }
    let (lo, hi) = value_range(bars.iter().flat_map(|(b, t, _)| [*b, *t])).unwrap_or((0.0, 0.0));
    let ys = nice_scale(lo, hi, true);
    let f = Fmt::new(&s.number_format);
    let plot = frame(ctx, area, CatAxis::Labels(labels, &[]), &ValAxis { scale: ys, fmt: &f }, None, false, chart.gridlines);
    if !plot.ok() {
        return;
    }
    let cw = plot.w / ncat as f32;
    let bw = cw / 1.5;
    let vy = |v: f64| plot.bottom() - ys.frac(v) * plot.h;
    let color = |kind: usize| match kind {
        1 => UP,
        2 => DOWN,
        _ => s.color,
    };
    // On screen at subpixel spacing, merge each colour (total, up, down) per pixel column.
    // Where rising and falling runs overlap in both x and y within a column, split their shared
    // horizontal span into adjacent halves so neither colour covers the other; total sits last.
    let mut runs = PixelRuns::<3>::new(ctx, cw);
    let draw = |ctx: &mut Ctx, kind: usize, r: &Run| r.rect(ctx, bw, false, color(kind), None);
    let flush = |ctx: &mut Ctx, col: &mut [Vec<Run>; 3]| flush_waterfall_runs(ctx, col, bw, s.color);
    for (j, (b, t, kind)) in bars.iter().enumerate() {
        let x = plot.x + (j as f32 + 0.5) * cw - bw / 2.0;
        let (yb, yt) = (vy(*b), vy(*t));
        let (top, h) = (yb.min(yt), (yb - yt).abs().max(0.5));
        runs.at_with(ctx, x + bw / 2.0, &flush);
        runs.add(ctx, usize::from(*kind), [x, top, bw, h], (x, top, top + h), &draw);
        // Keep the connector spacing independent of mark merging.
        if j + 1 < bars.len() && ncat <= 500 && cw >= 1.0 {
            ctx.out.push(Prim::Line { pts: vec![[x + bw, yt], [x + cw, yt]], color: AXIS, width: 0.75, dash: true });
        }
        if chart.data_labels && ncat <= MAX_LABELS {
            let v = if *kind == 0 { *t } else { t - b };
            runs.label(ctx, (x + bw / 2.0, yb.min(yt) - 2.0), f.format(v, None), VAlign::Bottom);
        }
    }
    runs.finish_with(ctx, &flush);
}

// ---------------------------------------------------------------- funnel

pub(super) fn funnel(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let n = data.categories.len().max(s.values.len());
    if n == 0 {
        return;
    }
    let vals: Vec<f64> = (0..n).map(|j| s.values.get(j).copied().flatten().unwrap_or(0.0).abs()).collect();
    let max = vals.iter().copied().fold(0.0f64, f64::max);
    if max.is_nan() || max <= 0.0 {
        return;
    }
    let lw = ((0..n.min(2000)).map(|j| ctx.tw(&cat_label(data, j), LABEL_SIZE)).fold(0.0f32, f32::max) + 8.0).min(area.w * 0.35);
    let plot = Bx { x: area.x + lw, w: area.w - lw, ..area };
    if !plot.ok() {
        return;
    }
    let slot = plot.h / n as f32;
    let bh = slot * 0.85;
    let f = Fmt::new(&s.number_format);
    let show = slot >= LABEL_SIZE * 0.9;
    // Rows closer than a pixel are merged per pixel row: the bars are centred, so the widest covers the rest.
    let mut runs = PixelRuns::<1>::new(ctx, slot);
    let draw = |ctx: &mut Ctx, _: usize, r: &Run| r.rect(ctx, bh, true, s.color, None);
    for (j, v) in vals.iter().enumerate() {
        let bw = (*v / max) as f32 * plot.w;
        let x = plot.x + (plot.w - bw) / 2.0;
        let y = plot.y + j as f32 * slot + (slot - bh) / 2.0;
        runs.at(ctx, y, &draw);
        if bw > 0.0 {
            runs.add(ctx, 0, [x, y, bw, bh], (y, x, x + bw), &draw);
        }
        if show {
            let yc = y + bh / 2.0;
            if chart.data_labels {
                let t = f.format(s.values.get(j).copied().flatten().unwrap_or(0.0), None);
                let color = if ctx.tw(&t, LABEL_SIZE) + 4.0 <= bw { on(s.color) } else { TEXT };
                ctx.text(plot.cx(), yc, &t, LABEL_SIZE, color, (HAlign::Center, VAlign::Middle));
            }
            let l = ctx.fit(&cat_label(data, j), LABEL_SIZE, lw - 8.0);
            ctx.text(plot.x - 6.0, yc, &l, LABEL_SIZE, TEXT, (HAlign::Right, VAlign::Middle));
        }
    }
    runs.finish(ctx, &draw);
}

// ---------------------------------------------------------------- pie, doughnut, sunburst

const MIN_SLICE_SWEEP: f32 = 1e-4;

/// At most `cap` of the largest values, in category order. When a ring has more categories than
/// its share of the wedge budget allows, the big slices survive rather than the first ones.
fn largest_slices(vals: &[f64], cap: usize) -> Vec<(usize, f64)> {
    let mut idx: Vec<usize> = (0..vals.len()).collect();
    if idx.len() > cap {
        // Partition descends by value, so the first `cap` entries are the largest ones.
        idx.select_nth_unstable_by(cap - 1, |a, b| vals[*b].total_cmp(&vals[*a]));
        idx.truncate(cap);
        idx.sort_unstable();
    }
    idx.into_iter().map(|j| (j, vals[j])).collect()
}

/// One ring's geometry and separator stroke: the slices of a ring differ only in angle and colour.
struct Ring {
    cx: f32,
    cy: f32,
    outer: f32,
    inner: f32,
    stroke: Option<(Rgba, f32)>,
}

/// A wedge of `ring`, split at 12 o'clock when it crosses the end of the circle.
fn wedge(ctx: &mut Ctx, ring: &Ring, a0: f32, sweep: f32, fill: Rgba) {
    let Ring { cx, cy, outer, inner, stroke } = *ring;
    // A slice that starts past 12 o'clock still has to be split against 12 o'clock, not against
    // its unwrapped start: otherwise the half after TAU is drawn from 0 over its neighbours.
    let a0 = a0.rem_euclid(TAU);
    let a1 = a0 + sweep;
    if a1 <= TAU {
        ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0, a1, fill, stroke });
        return;
    }
    // The halves are filled without a stroke: each would outline its own radial edge at 12
    // o'clock, painting the white separator straight through the slice.
    ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0, a1: TAU, fill, stroke: None });
    ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: 0.0, a1: a1 - TAU, fill, stroke: None });
    if let Some((color, width)) = stroke {
        // One outline for the whole slice: the outer and inner arcs run through 12 o'clock, and
        // the two radial edges at the slice's own start and end close the path.
        let arc = |r: f32, from: f32, to: f32| -> Vec<[f32; 2]> {
            let steps = ((r.abs() * (to - from).abs() / 2.0).ceil() as usize).clamp(4, 512);
            let at = |a: f32| [cx + r * a.sin(), cy - r * a.cos()];
            (0..=steps).map(|k| at(from + (to - from) * k as f32 / steps as f32)).collect()
        };
        let mut pts = arc(outer, a0, a1);
        if inner > 0.0 {
            pts.extend(arc(inner, a1, a0));
        } else {
            pts.push([cx, cy]);
        }
        let start = pts[0];
        pts.push(start);
        ctx.out.push(Prim::Line { pts, color, width, dash: false });
    }
}

pub(super) fn pie(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, inner: f32, names: bool) {
    let Some(s) = data.series.first() else { return };
    let vals: Vec<f64> = s.values.iter().map(|v| v.map(f64::abs).unwrap_or(0.0)).collect();
    let total: f64 = vals.iter().sum();
    if !(total.is_finite() && total > 0.0) {
        return;
    }
    let (cx, cy) = (area.cx(), area.cy());
    let r = area.w.min(area.h) / 2.0 * 0.92;
    if r < 2.0 {
        return;
    }
    let ri = r * inner;
    let ring = Ring { cx, cy, outer: r, inner: ri, stroke: Some((WHITE, 1.5)) };
    let f = Fmt::new(&s.number_format);
    let tau = std::f64::consts::TAU;
    let mut a = f64::from(chart.first_slice_angle % 360) * tau / 360.0;
    let min_sweep = f64::from(MIN_SLICE_SWEEP);
    let mut labels = Vec::new();
    // Slices too thin to draw alone (1e-4 radians or less) are drawn together, up to a pixel of
    // arc at a time, in the colour of the largest one: start angle, sweep, largest slice, its value.
    // Such a group gets no separator: a white outline wider than the group would hide its fill.
    let mut thin: Option<(f64, f64, usize, f64)> = None;
    let thin_ring = Ring { stroke: None, ..ring };
    let draw_thin = |ctx: &mut Ctx, t: Option<(f64, f64, usize, f64)>| {
        // Even a small angle can span a pixel at a large radius.
        if let Some((a0, sweep, j, _)) = t
            && (sweep > min_sweep || sweep * f64::from(r) >= 1.0)
        {
            wedge(ctx, &thin_ring, a0 as f32, sweep as f32, point_color(data, j));
        }
    };
    for (j, v) in vals.iter().enumerate() {
        let sweep = *v / total * tau;
        if sweep <= min_sweep {
            if sweep > 0.0 {
                let t = thin.get_or_insert((a, 0.0, j, *v));
                t.1 += sweep;
                if *v > t.3 {
                    (t.2, t.3) = (j, *v);
                }
                if t.1 * f64::from(r) >= 1.0 {
                    draw_thin(ctx, thin.take());
                }
            }
        } else {
            draw_thin(ctx, thin.take());
            let fill = point_color(data, j);
            wedge(ctx, &ring, a as f32, sweep as f32, fill);
            if (chart.data_labels || names) && vals.len() <= MAX_LABELS {
                let t = if names { cat_label(data, j).into_owned() } else { f.format(s.values.get(j).copied().flatten().unwrap_or(0.0), None) };
                let mid = (a + sweep / 2.0) as f32;
                let rr = if ri > 0.0 { (r + ri) / 2.0 } else { r * 0.65 };
                let room = sweep as f32 * rr;
                if ctx.tw(&t, LABEL_SIZE) <= room.max(r - ri) && room >= LABEL_SIZE {
                    labels.push((cx + rr * mid.sin(), cy - rr * mid.cos(), t, on(fill)));
                }
            }
        }
        a += sweep;
    }
    draw_thin(ctx, thin);
    for (x, y, t, c) in labels {
        ctx.text(x, y, &t, LABEL_SIZE, c, (HAlign::Center, VAlign::Middle));
    }
}

/// Excel's doughnut: every series is one concentric ring, the first series innermost (measured in
/// Excel: ring outer radii ≈0.83, 0.92 and 1.0 of the plot radius for series 1, 2 and 3). The hole
/// size and first slice angle come from the chart; each ring is scaled to its own total.
pub(super) fn doughnut(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let nser = data.series.len().min(MAX_SERIES);
    if nser == 0 {
        return;
    }
    let (cx, cy) = (area.cx(), area.cy());
    let r = area.w.min(area.h) / 2.0 * 0.92;
    if r < 2.0 {
        return;
    }
    let hole = f32::from(chart.hole_size.clamp(10, 90)) / 100.0;
    let ri = r * hole;
    let thick = (r - ri) / nser as f32;
    // A ring thinner than a pixel would vanish. Rather than suppressing the whole chart when there
    // are more series than the annulus has pixels, keep the outer rings at one pixel each and drop
    // the innermost series that no longer fit: Excel's order makes the first series the innermost,
    // so the outermost rings are the ones worth keeping.
    let band = thick.max(1.0);
    let start = (chart.first_slice_angle % 360) as f32 * TAU / 360.0;
    // Only rings with a pixel of band are drawn, and the wedge budget is shared across them in
    // drawing order: the innermost ring (the first series) gets its slices first, and the outer
    // rings are capped instead of the series × category product growing without bound.
    let rings: Vec<(&SeriesData, f32, f32)> = data
        .series
        .iter()
        .take(nser)
        .enumerate()
        .filter_map(|(si, s)| {
            let outer = (r - (nser - 1 - si) as f32 * band).min(r);
            let inner = (r - (nser - si) as f32 * band).max(ri);
            (outer - inner >= 1.0).then_some((s, outer, inner))
        })
        .collect();
    let mut budget = MAX_WEDGES;
    let mut labels = Vec::new();
    for (k, (s, outer, inner)) in rings.iter().enumerate() {
        // The white separator is 1.5 units wide, wider than a one-pixel band: on a thin ring it
        // would paint over the fill of this ring and its neighbour, so such rings keep only fill.
        let stroke = if outer - inner > 1.0 { Some((WHITE, 1.5)) } else { None };
        let ring = Ring { cx, cy, outer: *outer, inner: *inner, stroke };
        let vals: Vec<f64> = s.values.iter().map(|v| v.map(f64::abs).unwrap_or(0.0)).collect();
        let cap = (budget / (rings.len() - k)).max(1);
        let slices = largest_slices(&vals, cap);
        let total: f64 = slices.iter().map(|(_, v)| *v).sum();
        if !(total.is_finite() && total > 0.0) {
            continue;
        }
        let n = slices.len();
        budget = budget.saturating_sub(n);
        let f = Fmt::new(&s.number_format);
        let mut a = start;
        for (j, v) in slices {
            let sweep = (v / total) as f32 * TAU;
            if sweep > MIN_SLICE_SWEEP {
                let fill = point_color(data, j);
                wedge(ctx, &ring, a, sweep, fill);
                if chart.data_labels && n <= MAX_LABELS {
                    let t = f.format(s.values.get(j).copied().flatten().unwrap_or(0.0), None);
                    let mid = a + sweep / 2.0;
                    let rr = (outer + inner) / 2.0;
                    if ctx.tw(&t, LABEL_SIZE) <= (sweep * rr).max(outer - inner) && sweep * rr >= LABEL_SIZE {
                        labels.push((cx + rr * mid.sin(), cy - rr * mid.cos(), t, on(fill)));
                    }
                }
            }
            a += sweep;
        }
    }
    for (x, y, t, c) in labels {
        ctx.text(x, y, &t, LABEL_SIZE, c, (HAlign::Center, VAlign::Middle));
    }
}

// ---------------------------------------------------------------- treemap

/// Worst aspect ratio of a row with the given area sum, smallest and largest item, laid along `side`.
fn worst(s: f64, mn: f64, mx: f64, side: f64) -> f64 {
    if s <= 0.0 || side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = s * s;
    let w2 = side * side;
    (w2 * mx / s2).max(s2 / (w2 * mn))
}

/// Squarified treemap layout of (index, value) items, sorted descending, into `r`; each block
/// comes back with its index and value.
pub(super) fn squarify(items: &[(usize, f64)], r: Bx) -> Vec<(usize, f64, Bx)> {
    let total: f64 = items.iter().map(|i| i.1).sum();
    let area = (r.w as f64) * (r.h as f64);
    if !(total > 0.0 && area > 0.0) {
        return vec![];
    }
    let scale = area / total;
    let mut out = Vec::with_capacity(items.len());
    let mut rem = r;
    let mut row: Vec<(usize, f64, f64)> = Vec::new();
    let (mut sum, mut mn, mut mx) = (0.0f64, f64::INFINITY, 0.0f64);
    let mut i = 0;
    let layout = |row: &[(usize, f64, f64)], rem: &mut Bx, out: &mut Vec<(usize, f64, Bx)>| {
        let s: f64 = row.iter().map(|x| x.1).sum();
        if s <= 0.0 {
            return;
        }
        if rem.w >= rem.h {
            let cw = (s / rem.h.max(1e-6) as f64) as f32;
            let mut y = rem.y;
            for (j, a, v) in row {
                let h = (*a / cw.max(1e-6) as f64) as f32;
                out.push((*j, *v, Bx { x: rem.x, y, w: cw, h }));
                y += h;
            }
            rem.x += cw;
            rem.w = (rem.w - cw).max(0.0);
        } else {
            let rh = (s / rem.w.max(1e-6) as f64) as f32;
            let mut x = rem.x;
            for (j, a, v) in row {
                let w = (*a / rh.max(1e-6) as f64) as f32;
                out.push((*j, *v, Bx { x, y: rem.y, w, h: rh }));
                x += w;
            }
            rem.y += rh;
            rem.h = (rem.h - rh).max(0.0);
        }
    };
    while let Some(&(j, v)) = items.get(i) {
        let a = v * scale;
        let side = rem.w.min(rem.h) as f64;
        // Sum, smallest and largest item of the open row, kept incrementally (same fold order as
        // summing the row afresh, so the numbers are bit-identical).
        let with = (sum + a, mn.min(a), mx.max(a));
        if row.is_empty() || worst(with.0, with.1, with.2, side) <= worst(sum, mn, mx, side) {
            row.push((j, a, v));
            (sum, mn, mx) = with;
            i += 1;
        } else {
            layout(&row, &mut rem, &mut out);
            row.clear();
            (sum, mn, mx) = (0.0, f64::INFINITY, 0.0);
        }
    }
    if !row.is_empty() {
        layout(&row, &mut rem, &mut out);
    }
    out
}

pub(super) fn treemap(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let mut items: Vec<(usize, f64)> =
        s.values.iter().take(MAX_MARKERS).enumerate().filter_map(|(j, v)| v.filter(|v| *v > 0.0).map(|v| (j, v))).collect();
    items.sort_by(|a, b| b.1.total_cmp(&a.1));
    let f = Fmt::new(&s.number_format);
    for (j, v, b) in squarify(&items, area) {
        let fill = point_color(data, j);
        ctx.rect(b.x, b.y, b.w, b.h, fill, Some((WHITE, 1.5)));
        if b.w > 24.0 && b.h > LABEL_SIZE * 1.6 {
            let name = ctx.fit(&cat_label(data, j), LABEL_SIZE, b.w - 8.0);
            ctx.text(b.x + 4.0, b.y + 4.0, &name, LABEL_SIZE, on(fill), (HAlign::Left, VAlign::Top));
            if chart.data_labels && b.h > LABEL_SIZE * 3.2 {
                let t = ctx.fit(&f.format(v, None), LABEL_SIZE, b.w - 8.0);
                ctx.text(b.x + 4.0, b.y + 4.0 + LABEL_SIZE * 1.4, &t, LABEL_SIZE, on(fill), (HAlign::Left, VAlign::Top));
            }
        }
    }
}

// ---------------------------------------------------------------- radar

pub(super) fn radar(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let ncat = data.categories.len().max(data.series.iter().map(|s| s.values.len()).max().unwrap_or(0)).min(1000);
    if ncat == 0 {
        return;
    }
    let labels: Vec<String> = (0..ncat).map(|j| cat_label(data, j).into_owned()).collect();
    let lw = labels.iter().map(|t| ctx.tw(t, LABEL_SIZE)).fold(0.0f32, f32::max).min(area.w * 0.2);
    let r = ((area.w - 2.0 * (lw + 8.0)).min(area.h - 2.0 * (LABEL_SIZE * 1.4 + 6.0)) / 2.0).max(0.0);
    if r < 5.0 {
        return;
    }
    let (cx, cy) = (area.cx(), area.cy());
    let (lo, hi) = value_range(data.series.iter().flat_map(|s| s.values.iter().flatten().copied())).unwrap_or((0.0, 0.0));
    let sc = nice_scale(lo, hi, true);
    let f = Fmt::new(data.series.first().map(|s| s.number_format.as_str()).unwrap_or("General"));
    let ang = |j: usize| j as f32 / ncat as f32 * TAU;
    let pt = |a: f32, rr: f32| [cx + rr * a.sin(), cy - rr * a.cos()];
    let ticks = sc.ticks();
    let spacing = r / ticks.len().saturating_sub(1).max(1) as f32;
    let every = ((LABEL_SIZE * 1.3 / spacing.max(1e-3)).ceil() as usize).max(1);
    for (ti, t) in ticks.into_iter().enumerate() {
        let rr = sc.frac(t) * r;
        if rr > 0.5 && chart.gridlines {
            let mut ring: Vec<[f32; 2]> = (0..ncat).map(|j| pt(ang(j), rr)).collect();
            if ncat < 3 {
                ring = (0..=48).map(|k| pt(k as f32 / 48.0 * TAU, rr)).collect();
            } else if let Some(p) = ring.first().copied() {
                ring.push(p);
            }
            ctx.line(ring, GRID, 0.75);
        }
        if ti % every == 0 {
            ctx.text(cx - 3.0, cy - rr, &f.format(t, Some(sc.step)), LABEL_SIZE * 0.9, TEXT, (HAlign::Right, VAlign::Middle));
        }
    }
    let step = ncat.div_ceil(72).max(1);
    for j in (0..ncat).step_by(step) {
        let a = ang(j);
        ctx.line(vec![[cx, cy], pt(a, r)], GRID, 0.75);
        let p = pt(a, r + 6.0);
        let (sa, ca) = (a.sin(), a.cos());
        let align = if sa > 0.1 {
            HAlign::Left
        } else if sa < -0.1 {
            HAlign::Right
        } else {
            HAlign::Center
        };
        let valign = if ca > 0.1 {
            VAlign::Bottom
        } else if ca < -0.1 {
            VAlign::Top
        } else {
            VAlign::Middle
        };
        let t = ctx.fit(labels.get(j).map(String::as_str).unwrap_or(""), LABEL_SIZE, lw.max(20.0));
        ctx.text(p[0], p[1], &t, LABEL_SIZE, TEXT, (align, valign));
    }
    for s in &data.series {
        let mut pts: Vec<[f32; 2]> = (0..ncat).map(|j| pt(ang(j), sc.frac(s.values.get(j).copied().flatten().unwrap_or(sc.min)) * r)).collect();
        if let Some(p) = pts.first().copied() {
            pts.push(p);
        }
        ctx.line(pts, s.color, 2.0);
    }
}

// ---------------------------------------------------------------- box & whisker

fn quantile(sorted: &[f64], q: f64, method: QuartileMethod) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    // Clamp exclusive ranks for short samples so one or two points remain drawable.
    let pos = match method {
        QuartileMethod::Inclusive => q * (n - 1) as f64,
        QuartileMethod::Exclusive => (q * (n as f64 + 1.0) - 1.0).clamp(0.0, (n - 1) as f64),
    };
    let i = pos.floor() as usize;
    let frac = pos - i as f64;
    let a = sorted.get(i).copied().unwrap_or(0.0);
    let b = sorted.get(i + 1).copied().unwrap_or(a);
    a + (b - a) * frac
}

pub(super) fn box_whisker(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let labels: Vec<String> = data.series.iter().map(|s| s.name.clone()).collect();
    let Some((lo, hi)) = value_range(data.series.iter().flat_map(|s| s.values.iter().flatten().copied())) else { return };
    let ys = nice_scale(lo, hi, false);
    let f = Fmt::new(data.series.first().map(|s| s.number_format.as_str()).unwrap_or("General"));
    let plot = frame(ctx, area, CatAxis::Labels(Labels::List(&labels), &[]), &ValAxis { scale: ys, fmt: &f }, None, false, chart.gridlines);
    if !plot.ok() {
        return;
    }
    let n = data.series.len().max(1);
    let cw = plot.w / n as f32;
    let bw = (cw * 0.4).min(80.0);
    let vy = |v: f64| plot.bottom() - ys.frac(v) * plot.h;
    for (i, s) in data.series.iter().enumerate() {
        let mut v: Vec<f64> = s.values.iter().flatten().copied().collect();
        if v.is_empty() {
            continue;
        }
        v.sort_by(f64::total_cmp);
        let method = chart.series.get(i).map(|s| s.quartiles).unwrap_or_default();
        let (q1, med, q3) = (quantile(&v, 0.25, method), quantile(&v, 0.5, method), quantile(&v, 0.75, method));
        let iqr = q3 - q1;
        let (flo, fhi) = (q1 - 1.5 * iqr, q3 + 1.5 * iqr);
        let wlo = v.iter().copied().find(|x| *x >= flo).unwrap_or(q1);
        let whi = v.iter().rev().copied().find(|x| *x <= fhi).unwrap_or(q3);
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        let c = plot.x + (i as f32 + 0.5) * cw;
        ctx.vline(c, vy(whi), vy(q3), s.color, 1.25);
        ctx.vline(c, vy(q1), vy(wlo), s.color, 1.25);
        ctx.hline(c - bw / 4.0, c + bw / 4.0, vy(whi), s.color, 1.25);
        ctx.hline(c - bw / 4.0, c + bw / 4.0, vy(wlo), s.color, 1.25);
        let (yt, yb) = (vy(q3), vy(q1));
        ctx.rect(c - bw / 2.0, yt, bw, (yb - yt).max(0.5), s.color, None);
        ctx.hline(c - bw / 2.0, c + bw / 2.0, vy(med), WHITE, 1.5);
        let (mx, my, d) = (c, vy(mean), 3.0);
        ctx.line(vec![[mx - d, my - d], [mx + d, my + d]], WHITE, 1.25);
        ctx.line(vec![[mx - d, my + d], [mx + d, my - d]], WHITE, 1.25);
        for o in v.iter().filter(|x| **x < flo || **x > fhi).take(MAX_MARKERS) {
            ctx.out.push(Prim::Circle { cx: c, cy: vy(*o), r: 2.5, fill: None, stroke: Some((s.color, 1.0)) });
        }
    }
}

// ---------------------------------------------------------------- stock

pub(super) fn stock(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let ncat = data.categories.len().max(data.series.iter().map(|s| s.values.len()).max().unwrap_or(0));
    if ncat == 0 {
        return;
    }
    let labels = Labels::cats(data, ncat);
    let Some((lo, hi)) = value_range(data.series.iter().flat_map(|s| s.values.iter().flatten().copied())) else { return };
    let ys = nice_scale(lo, hi, false);
    let f = Fmt::new(data.series.first().map(|s| s.number_format.as_str()).unwrap_or("General"));
    let plot = frame(ctx, area, CatAxis::Labels(labels, &[]), &ValAxis { scale: ys, fmt: &f }, None, false, chart.gridlines);
    if !plot.ok() {
        return;
    }
    let ser = |k: usize| data.series.get(k);
    let (open, high, low, close) = match data.series.len() {
        0 => return,
        1 => (None, None, None, ser(0)),
        2 => (None, ser(0), ser(1), None),
        3 => (None, ser(0), ser(1), ser(2)),
        _ => (ser(0), ser(1), ser(2), ser(3)),
    };
    let get = |s: Option<&SeriesData>, j: usize| s.and_then(|s| s.values.get(j).copied().flatten());
    let cw = plot.w / ncat as f32;
    let tick = (cw * 0.25).max(1.0);
    let vy = |v: f64| plot.bottom() - ys.frac(v) * plot.h;
    let bw = (cw * 0.5).max(1.0);
    // Shapes of categories closer than a pixel are merged per pixel column, each kind apart: the
    // high-low line, rising and falling bodies, close ticks and close dots. Such bodies are a
    // pixel wide, so their outline covers the fill and a merged body is drawn solid.
    const HIGH_LOW: usize = 0;
    const RISE: usize = 1;
    const FALL: usize = 2;
    const TICK: usize = 3;
    const DOT: usize = 4;
    let mut runs = PixelRuns::<5>::new(ctx, cw);
    let draw = |ctx: &mut Ctx, style: usize, r: &Run| {
        let [x, y, w, _] = r.first;
        match style {
            HIGH_LOW if r.merged => ctx.rect(r.a0 - 0.625, r.lo, r.a1 - r.a0 + 1.25, r.hi - r.lo, STOCK, None),
            HIGH_LOW => ctx.vline(x, y, w, STOCK, 1.25),
            RISE if !r.merged => r.rect(ctx, bw, false, WHITE, Some((STOCK, 1.0))),
            RISE | FALL => r.rect(ctx, bw, false, STOCK, Some((STOCK, 1.0))),
            TICK if r.merged => ctx.rect(r.a0, r.lo, r.a1 - r.a0 + tick, r.hi - r.lo, STOCK, None),
            TICK => ctx.hline(x, y, w, STOCK, 1.25),
            _ if r.merged => ctx.out.push(Prim::Rect {
                x: r.a0 - 2.5,
                y: r.lo,
                w: r.a1 - r.a0 + 5.0,
                h: r.hi - r.lo,
                fill: Some(STOCK),
                stroke: None,
                radius: 2.5,
            }),
            _ => ctx.out.push(Prim::Circle { cx: x, cy: y, r: 2.5, fill: Some(STOCK), stroke: None }),
        }
    };
    for j in 0..ncat {
        let c = plot.x + (j as f32 + 0.5) * cw;
        runs.at(ctx, c, &draw);
        if let (Some(h), Some(l)) = (get(high, j), get(low, j)) {
            let (yh, yl) = (vy(h), vy(l));
            runs.add(ctx, HIGH_LOW, [c, yh, yl, 0.0], (c, yh.min(yl), yh.max(yl)), &draw);
        }
        match (get(open, j), get(close, j)) {
            (Some(o), Some(cl)) => {
                let (yo, yc) = (vy(o), vy(cl));
                let (x, top, h) = (c - bw / 2.0, yo.min(yc), (yo - yc).abs().max(0.75));
                runs.add(ctx, if cl >= o { RISE } else { FALL }, [x, top, bw, h], (x, top, top + h), &draw);
            }
            (None, Some(cl)) => {
                let y = vy(cl);
                if high.is_some() {
                    runs.add(ctx, TICK, [c, c + tick, y, 0.0], (c, y - 0.625, y + 0.625), &draw);
                } else {
                    runs.add(ctx, DOT, [c, y, 0.0, 0.0], (c, y - 2.5, y + 2.5), &draw);
                }
            }
            _ => {}
        }
    }
    runs.finish(ctx, &draw);
}

#[cfg(test)]
mod quartile_tests {
    use super::*;

    #[test]
    fn box_whisker_default_quartiles_are_exclusive() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        assert_eq!(quantile(&values, 0.25, QuartileMethod::default()), 1.75);
        assert_eq!(quantile(&values, 0.5, QuartileMethod::default()), 3.5);
        assert_eq!(quantile(&values, 0.75, QuartileMethod::default()), 5.25);
    }

    #[test]
    fn quartile_methods_and_short_samples() {
        for (values, exclusive, inclusive) in [
            (vec![1., 2., 3.], (1., 3.), (1.5, 2.5)),
            (vec![1., 2., 3., 4.], (1.25, 3.75), (1.75, 3.25)),
            (vec![1., 2., 3., 4., 5.], (1.5, 4.5), (2., 4.)),
            (vec![1., 2., 3., 4., 5., 6., 7.], (2., 6.), (2.5, 5.5)),
            (vec![1., 1., 2., 3., 5., 8.], (1., 5.75), (1.25, 4.5)),
            (vec![1., 2.], (1., 2.), (1.25, 1.75)),
            (vec![1.], (1., 1.), (1., 1.)),
            (vec![], (0., 0.), (0., 0.)),
        ] {
            for (method, expected) in [(QuartileMethod::Exclusive, exclusive), (QuartileMethod::Inclusive, inclusive)] {
                assert_eq!((quantile(&values, 0.25, method), quantile(&values, 0.75, method)), expected);
            }
        }
    }
}
