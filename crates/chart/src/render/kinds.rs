use std::collections::HashMap;

use super::effects;
use super::fill;
use super::frame::{AxisUnit, Bx, CatAxis, ValAxis, frame, on, value_range};
use super::legend::{cat_label, pareto_line_color, point_color};
use super::lines::{decimate, style_series};
use super::pattern;
use super::points;
use super::{
    AXIS, Chart, ChartData, Ctx, DOWN, Fmt, GRID, HAlign, LABEL_SIZE, MAX_CATS, MAX_LABELS, MAX_LINE_PTS, MAX_MARKERS, MAX_SERIES, MAX_WEDGES,
    PointLabel, Prim, QuartileMethod, Rgba, STOCK, Scale, SeriesData, TAU, TEXT, UP, VAlign, WHITE, clean, nice_scale, point_label,
};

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

/// Number of label positions a histogram actually renders: one per bin, not one per source value.
pub fn histogram_label_count(data: &ChartData) -> usize {
    let Some(s) = data.series.first() else { return 0 };
    let vals: Vec<f64> = s.values.iter().flatten().copied().collect();
    histogram_bins(&vals, &Fmt::new("General")).map_or(vals.len(), |(labels, _)| labels.len())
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
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels, &[]),
        &ValAxis { scale: ys, fmt: &fc, unit: AxisUnit::of(&chart.format.y_axis, &ys) },
        None,
        false,
        chart,
    );
    if !plot.ok() {
        return;
    }
    let cw = plot.w / bins as f32;
    let from = ctx.out.len();
    for (b, c) in counts.iter().enumerate() {
        let top = plot.bottom() - ys.frac(*c as f64) * plot.h;
        let x = plot.x + b as f32 * cw;
        ctx.rect(x, top, cw, plot.bottom() - top, s.color, Some((WHITE, 0.75)));
        if chart.data_labels
            && let Some(label) = point_label(chart, 0, b, *c as f64, ("General", &s.name, labels.get(b).map(String::as_str), None))
        {
            ctx.data_label_point(x + cw / 2.0, top - 2.0, &label, LABEL_SIZE, TEXT, HAlign::Center, VAlign::Bottom, s.color);
        }
    }
    ctx.mark_series(from, 0);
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
        let n = data.categories.len().max(s.values.len()).min(MAX_CATS);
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
            match index.get(&label) {
                Some(&i) => {
                    if let Some(g) = groups.get_mut(i) {
                        g.1 += v;
                    }
                }
                None => {
                    index.insert(label.clone(), groups.len());
                    groups.push((label, v));
                }
            }
        }
        // Largest first; a stable sort keeps first-appearance order for equal sums.
        groups.sort_by(|a, b| b.1.total_cmp(&a.1));
        (groups.iter().map(|(l, _)| l.clone()).collect(), groups.iter().map(|(_, v)| *v).collect())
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
    let ys2 = Scale { min: 0.0, max: 1.0, step: 0.2, logarithmic: false, reversed: false };
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels, &[]),
        &ValAxis { scale: ys, fmt: &value_fmt, unit: AxisUnit::of(&chart.format.y_axis, &ys) },
        Some(&ValAxis { scale: ys2, fmt: &pct, unit: AxisUnit::NONE }),
        false,
        chart,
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
    // `frame` reverses the category labels but not their slots; use the same slot for every mark
    // of a category. The cumulative total still accumulates in descending value order, so the
    // line stays a Pareto curve while its points follow the reversed axis.
    let slot = |j: usize| if chart.format.x_axis.reversed { n - 1 - j } else { j };
    let mut pts = Vec::with_capacity(n);
    let mut cum = 0.0;
    for (j, v) in vals.iter().enumerate() {
        let x = plot.x + (slot(j) as f32 + 0.5) * cw;
        let yv = plot.bottom() - ys.frac(*v) * plot.h;
        ctx.rect(x - bw / 2.0, yv.min(y0), bw, (y0 - yv).abs().max(0.5), s.color, None);
        if chart.data_labels && n <= MAX_LABELS {
            let t = value_fmt.format(*v, None);
            if *v >= 0.0 {
                ctx.text(x, yv.min(y0) - 2.0, &t, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
            } else {
                ctx.text(x, yv.max(y0) + 2.0, &t, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Top));
            }
        }
        if cumulative {
            cum += *v;
            let frac = (cum / total).clamp(0.0, 1.0) as f32;
            pts.push([x, plot.bottom() - frac * plot.h]);
        }
    }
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

pub(super) fn waterfall(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let mut ncat = data.categories.len().max(s.values.len()).min(MAX_CATS);
    if ncat == 0 {
        return;
    }
    let mut labels: Vec<String> = (0..ncat).map(|j| cat_label(data, j)).collect();
    let mut vals: Vec<f64> = (0..ncat).map(|j| s.values.get(j).copied().flatten().unwrap_or(0.0)).collect();
    let mut is_total = vec![false; ncat];
    let last_total = labels.last().is_some_and(|l| l.to_lowercase().contains("total"));
    if let Some(t) = is_total.last_mut() {
        *t = last_total;
    }
    if !last_total {
        labels.push("Total".into());
        vals.push(0.0);
        is_total.push(true);
        ncat += 1;
    }
    let mut bars = Vec::with_capacity(ncat);
    let mut cum = 0.0f64;
    for (j, v) in vals.iter().enumerate() {
        if is_total.get(j).copied().unwrap_or(false) {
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
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels, &[]),
        &ValAxis { scale: ys, fmt: &f, unit: AxisUnit::of(&chart.format.y_axis, &ys) },
        None,
        false,
        chart,
    );
    if !plot.ok() {
        return;
    }
    let cw = plot.w / ncat as f32;
    let bw = cw / 1.5;
    let vy = |v: f64| plot.bottom() - ys.frac(v) * plot.h;
    let from = ctx.out.len();
    for (j, (b, t, kind)) in bars.iter().enumerate() {
        let color = match kind {
            1 => UP,
            2 => DOWN,
            _ => s.color,
        };
        let x = plot.x + (j as f32 + 0.5) * cw - bw / 2.0;
        let (yb, yt) = (vy(*b), vy(*t));
        ctx.rect(x, yb.min(yt), bw, (yb - yt).abs().max(0.5), color, None);
        if j + 1 < bars.len() && ncat <= 500 {
            ctx.out.push(Prim::Line { pts: vec![[x + bw, yt], [x + cw, yt]], color: AXIS, width: 0.75, dash: true });
        }
        if chart.data_labels
            && ncat <= MAX_LABELS
            && let Some(label) = point_label(
                chart,
                0,
                j,
                if *kind == 0 { *t } else { t - b },
                (s.source_number_format(j), &s.name, labels.get(j).map(String::as_str), None),
            )
        {
            ctx.data_label_point(x + bw / 2.0, yb.min(yt) - 2.0, &label, LABEL_SIZE, TEXT, HAlign::Center, VAlign::Bottom, color);
        }
    }
    ctx.mark_series(from, 0);
}

// ---------------------------------------------------------------- funnel

pub(super) fn funnel(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let Some(s) = data.series.first() else { return };
    let n = data.categories.len().max(s.values.len()).min(MAX_CATS);
    if n == 0 {
        return;
    }
    let vals: Vec<f64> = (0..n).map(|j| s.values.get(j).copied().flatten().unwrap_or(0.0).abs()).collect();
    let max = vals.iter().copied().fold(0.0f64, f64::max);
    if max.is_nan() || max <= 0.0 {
        return;
    }
    let labels: Vec<String> = (0..n).map(|j| cat_label(data, j)).collect();
    let lw = (labels.iter().take(2000).map(|t| ctx.tw(t, LABEL_SIZE)).fold(0.0f32, f32::max) + 8.0).min(area.w * 0.35);
    let plot = Bx { x: area.x + lw, w: area.w - lw, ..area };
    if !plot.ok() {
        return;
    }
    let slot = plot.h / n as f32;
    let bh = slot * 0.85;
    let show = slot >= LABEL_SIZE * 0.9;
    let from = ctx.out.len();
    for (j, v) in vals.iter().enumerate() {
        let bw = (*v / max) as f32 * plot.w;
        let x = plot.x + (plot.w - bw) / 2.0;
        let y = plot.y + j as f32 * slot + (slot - bh) / 2.0;
        if bw > 0.0 {
            ctx.rect(x, y, bw, bh, s.color, None);
        }
        if show {
            let yc = y + bh / 2.0;
            if chart.data_labels {
                let value = s.values.get(j).copied().flatten().unwrap_or(0.0);
                if let Some(label) = point_label(chart, 0, j, value, (s.source_number_format(j), &s.name, labels.get(j).map(String::as_str), None)) {
                    let color = if ctx.tw(&label.text, LABEL_SIZE) + 4.0 <= bw { on(s.color) } else { TEXT };
                    ctx.data_label_point(plot.cx(), yc, &label, LABEL_SIZE, color, HAlign::Center, VAlign::Middle, s.color);
                }
            }
            let l = ctx.fit(labels.get(j).map(String::as_str).unwrap_or(""), ctx.font_size("x_axis", LABEL_SIZE), lw - 8.0);
            ctx.text_role("x_axis", plot.x - 6.0, yc, &l, LABEL_SIZE, TEXT, HAlign::Right, VAlign::Middle);
        }
    }
    ctx.mark_series(from, 0);
}

// ---------------------------------------------------------------- pie, doughnut, sunburst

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
#[derive(Clone, Copy)]
struct Ring {
    cx: f32,
    cy: f32,
    outer: f32,
    inner: f32,
    stroke: Option<(Rgba, f32)>,
}

/// A wedge of `ring`, split at 12 o'clock when it crosses the end of the circle. A renderable
/// picture replaces the flat fill with image pixels masked to the sector; failing that, a
/// renderable pattern replaces it with motifs clipped to the sector, then a renderable point
/// gradient with bands. When the sector is too degenerate to draw them, its background/midpoint
/// colour is used instead.
#[allow(clippy::too_many_arguments)]
fn wedge(
    ctx: &mut Ctx,
    ring: &Ring,
    a0: f32,
    sweep: f32,
    fill: Rgba,
    picture: Option<&gridcraft_model::ChartPictureFill>,
    gradient: Option<&gridcraft_model::ChartGradient>,
    pattern: Option<&gridcraft_model::ChartPattern>,
    fx: Option<&gridcraft_model::ChartEffects>,
    budget: &mut usize,
) {
    let Ring { cx, cy, outer, inner, stroke } = *ring;
    if sweep <= 1e-4 {
        return;
    }
    // Backdrop effects sit behind the fills; inner shadow/soft edge are alpha overlays painted
    // after them (and before the separator line so the line stays crisp).
    let start = a0.rem_euclid(TAU);
    let fx = fx.filter(|e| !e.is_default());
    let a1 = start + sweep;
    let mut clip = wedge_outline(cx, cy, outer, inner, start, a1);
    clip.pop();
    let picture_prims = picture.and_then(|p| {
        let rect = fill::polygon_rect(&clip)?;
        fill::picture_prims(rect, p, Some(&clip))
    });
    let pattern = pattern.filter(|p| pattern::renderable(p));
    let pattern_prims =
        if picture_prims.is_none() { pattern.and_then(|p| pattern::wedge_prims(cx, cy, outer, inner, start, sweep, p)) } else { None };
    let bands = if picture_prims.is_some() || pattern.is_some() {
        None
    } else {
        gradient.and_then(|g| {
            // Every band of the sector's projection receives at least one convex piece, so a
            // budget below `fill::BANDS` can never accept a band list: skip tessellation.
            if *budget < fill::BANDS {
                return None;
            }
            let bands = fill::wedge_bands(cx, cy, outer, inner, start, sweep, g)?;
            // Charge the polygons actually emitted: a radial piece can cross several bands, so
            // counting pieces plus bands would understate the allocation.
            if bands.len() > *budget {
                return None;
            }
            *budget -= bands.len();
            Some(bands)
        })
    };
    let fill = if picture_prims.is_some() {
        fill
    } else if let Some(p) = pattern {
        pattern::mid_color(p).unwrap_or(fill)
    } else if bands.is_none() {
        gradient.map_or(fill, fill::mid_color)
    } else {
        fill
    };
    let shape = effects::Shape::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1 };
    if let Some(fx) = fx {
        ctx.out.extend(effects::backdrop(&shape, fill, fx));
    }
    if let Some(prims) = picture_prims {
        ctx.out.extend(prims);
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx));
        }
        return;
    }
    if let Some(prims) = pattern_prims {
        ctx.out.extend(prims);
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx));
        }
        return;
    }
    if let Some(bands) = bands {
        ctx.out.extend(bands);
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx));
        }
        return;
    }
    // A slice that starts past 12 o'clock still has to be split against 12 o'clock, not against
    // its unwrapped start: otherwise the half after TAU is drawn from 0 over its neighbours.
    if a1 <= TAU {
        ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1, fill, stroke });
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx));
        }
        return;
    }
    // The halves are filled without a stroke: each would outline its own radial edge at 12
    // o'clock, painting the white separator straight through the slice.
    ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1: TAU, fill, stroke: None });
    ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: 0.0, a1: a1 - TAU, fill, stroke: None });
    if let Some(fx) = fx {
        ctx.out.extend(effects::overlay(&shape, fill, fx));
    }
    if let Some((color, width)) = stroke {
        ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
    }
}

/// Bands pie/doughnut slices may spend on point gradients; beyond it the slices keep the
/// gradient's midpoint colour, keeping the primitive list bounded.
const MAX_GRADIENT_WEDGE_BANDS: usize = 4096;

/// Places an `outsideEnd` label inside `area`: shorten its text to the room on its side of the
/// chart and keep the anchored text box within the boundary. The inside-label fit rule is
/// unchanged, and a label with no position never reaches here. `None` when even the legend-key
/// swatch (plus the label's padding) cannot fit on its side: the swatch cannot be shortened, so
/// no label that would cross the chart boundary is queued.
fn fit_outside_label(ctx: &Ctx, label: &PointLabel, (x, y): (f32, f32), area: Bx) -> Option<(String, f32, f32)> {
    let room = if x >= area.cx() { area.right() - x } else { x - area.x };
    let (text, size, style, bold) = ctx.label_paint(label, LABEL_SIZE);
    let swatch = if label.legend_key { (size * 0.85).max(1.0) + 2.0 } else { 0.0 };
    if swatch + 6.0 > 2.0 * room {
        return None;
    }
    let maxw = (2.0 * room - 6.0 - swatch).max(0.0);
    let text = ctx.fit_impl(&text, size, maxw, |t| ctx.tw_styled(t, size, bold, &style));
    // A backdrop and the painted font decide the label's height: a 9 pt default box fits in
    // less room than a 36 pt styled label with a 48.8 pt backdrop, which finalization would clip
    // while leaving the full-size text primitive. A shortened-to-empty label paints only its
    // legend-key swatch, so that is the height to check.
    let swatch_side = if label.legend_key { (size * 0.85).max(1.0) } else { 0.0 };
    let backdrop = label.fill.is_some() || ctx.format.data_label_options.as_ref().is_some_and(|options| !options.fill.is_default());
    let painted_h = if text.is_empty() { swatch_side } else { size * 1.3 + if backdrop { 2.0 } else { 0.0 } };
    if painted_h > area.h {
        return None;
    }
    let half = (swatch + ctx.tw_styled(&text, size, bold, &style)) / 2.0 + 1.0;
    let x = if area.w > 2.0 * half { x.clamp(area.x + half, area.right() - half) } else { area.cx() };
    // Clamp within the inset's own height, then add its offset: when the painted height equals
    // the inset height, `area.bottom()` (y + h) can round below `area.y + painted_h / 2`.
    let y = area.y + (y - area.y).clamp(painted_h / 2.0, area.h - painted_h / 2.0);
    Some((text, x, y))
}

/// A point's renderable gradient; the shared band budget is charged by [`wedge`] for the
/// polygons actually emitted, falling back to the midpoint colour when it runs out.
fn wedge_gradient(gradient: Option<&gridcraft_model::ChartGradient>) -> Option<&gridcraft_model::ChartGradient> {
    gradient.filter(|g| fill::renderable(g))
}

/// The pattern for slice `j`: the point's own pattern, else the series pattern unless the point
/// has its own solid fill or gradient (a point fill overrides the series' pattern).
fn slice_pattern(chart: &Chart, si: usize, j: usize) -> Option<&gridcraft_model::ChartPattern> {
    let point = points::point(chart, si, j);
    if let Some(p) = point.and_then(|p| p.pattern.as_ref()).filter(|p| pattern::renderable(p)) {
        return Some(p);
    }
    let overridden = point.is_some_and(|p| p.fill_color.is_some() || p.gradient.as_ref().is_some_and(fill::renderable));
    if overridden {
        return None;
    }
    chart.format.series.get(&si).and_then(|f| f.pattern.as_ref()).filter(|p| pattern::renderable(p))
}

/// The gradient for slice `j`: the point's own gradient, else the series gradient the pane's
/// Gradient Fill writes, unless the point sets a fill or gradient of its own.
fn slice_gradient(chart: &Chart, si: usize, j: usize) -> Option<&gridcraft_model::ChartGradient> {
    let point = points::point(chart, si, j);
    if let Some(gradient) = point.and_then(|p| p.gradient.as_ref()).filter(|g| fill::renderable(g)) {
        return Some(gradient);
    }
    if point.is_some_and(|p| p.fill_color.is_some()) {
        return None;
    }
    chart.format.series.get(&si).and_then(|style| style.gradient.as_ref()).filter(|g| fill::renderable(g))
}

/// The picture for slice `j`: the series picture unless the point has its own fill, gradient or
/// pattern (a point format outranks the series format).
fn slice_picture(chart: &Chart, si: usize, j: usize) -> Option<&gridcraft_model::ChartPictureFill> {
    let overridden = points::point(chart, si, j).is_some_and(|p| {
        p.fill_color.is_some() || p.gradient.as_ref().is_some_and(fill::renderable) || p.pattern.as_ref().is_some_and(pattern::renderable)
    });
    if overridden {
        return None;
    }
    chart.format.series.get(&si).and_then(|f| f.picture.as_ref())
}

/// One outline for a whole slice: the outer and inner arcs run through 12 o'clock, and the two
/// radial edges at the slice's own start and end close the path.
pub(crate) fn wedge_outline(cx: f32, cy: f32, outer: f32, inner: f32, a0: f32, a1: f32) -> Vec<[f32; 2]> {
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
    pts
}

pub(super) fn pie(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, inner: f32, names: bool) {
    let Some(s) = data.series.first() else { return };
    let vals: Vec<f64> = s.values.iter().take(MAX_CATS).map(|v| v.map(f64::abs).unwrap_or(0.0)).collect();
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
    let mut a = (chart.first_slice_angle % 360) as f32 * TAU / 360.0;
    let fx = chart.format.series.get(&0).map(|f| &f.effects);
    let mut band_budget = MAX_GRADIENT_WEDGE_BANDS;
    let mut labels: Vec<(f32, f32, Option<PointLabel<'_>>, String, Rgba, Rgba)> = Vec::new();
    let from = ctx.out.len();
    for (j, v) in vals.iter().enumerate() {
        let sweep = (*v / total) as f32 * TAU;
        if sweep > 1e-4 {
            // A slice's own format wins over its palette colour; the white separator is the default.
            let (fill, stroke) = points::point_fill(chart, 0, j, point_color(data, j), Some((WHITE, 1.5)));
            let picture = slice_picture(chart, 0, j);
            let pattern = slice_pattern(chart, 0, j);
            let requested = slice_gradient(chart, 0, j);
            let gradient = if picture.is_some() || pattern.is_some() { None } else { wedge_gradient(requested) };
            // Past the shared band budget the slice still keeps the gradient's midpoint colour.
            let fill = match (gradient, requested) {
                (None, Some(g)) => fill::mid_color(g),
                _ => fill,
            };
            let label_fill = pattern.and_then(pattern::mid_color).or_else(|| gradient.map(fill::mid_color)).unwrap_or(fill);
            wedge(ctx, &Ring { cx, cy, outer: r, inner: ri, stroke }, a, sweep, fill, picture, gradient, pattern, fx, &mut band_budget);
            if (chart.data_labels || names) && vals.len() <= MAX_LABELS {
                let mut label = if names {
                    None
                } else {
                    let value = s.values.get(j).copied().flatten().unwrap_or(0.0);
                    point_label(chart, 0, j, value, (s.source_number_format(j), &s.name, Some(&cat_label(data, j)), Some(*v / total)))
                };
                if names || label.is_some() {
                    let t = label.as_ref().map_or_else(|| cat_label(data, j), |label| label.text.clone());
                    let position = label.as_ref().and_then(|label| label.position);
                    let mid = a + sweep / 2.0;
                    let base = if ri > 0.0 { (r + ri) / 2.0 } else { r * 0.65 };
                    let (rr, color) = match position {
                        Some("outsideEnd") if !names => (r + 6.0, TEXT),
                        Some("insideEnd") if !names => (r - (r - ri) * 0.15, on(label_fill)),
                        _ => (base, on(label_fill)),
                    };
                    let room = sweep * base;
                    let outside = !names && position == Some("outsideEnd");
                    let budget = room.max(r - ri);
                    let placed = if outside {
                        label.as_mut().and_then(|label| {
                            let (text, x, y) = fit_outside_label(ctx, label, (cx + rr * mid.sin(), cy - rr * mid.cos()), area)?;
                            // The label primitive renders `label.text`, not the measured copy.
                            label.text = text.clone();
                            Some((text, x, y))
                        })
                    } else {
                        let t = if let Some(label) = label.as_mut() {
                            label.text = ctx.fit_label(label, LABEL_SIZE, budget);
                            label.text.clone()
                        } else {
                            t
                        };
                        Some((t, cx + rr * mid.sin(), cy - rr * mid.cos()))
                    };
                    if let Some((t, x, y)) = placed {
                        let (fits, needed) = match label.as_ref() {
                            Some(label) => (ctx.label_width(label, LABEL_SIZE) <= budget, LABEL_SIZE),
                            None => {
                                let style = ctx.format.text_style("x_axis");
                                let size = style.size.unwrap_or(LABEL_SIZE);
                                let painted = if style.caps.unwrap_or(false) { t.to_uppercase() } else { t.clone() };
                                (ctx.tw_styled(&painted, size, style.bold.unwrap_or(false), &style) <= budget, size)
                            }
                        };
                        if outside || (fits && room >= needed) {
                            labels.push((x, y, label, t, color, label_fill));
                        }
                    }
                }
            }
        }
        a += sweep;
    }
    for (x, y, label, t, c, key) in labels {
        if let Some(label) = label {
            ctx.data_label_point(x, y, &label, LABEL_SIZE, c, HAlign::Center, VAlign::Middle, key);
        } else {
            ctx.text_role("x_axis", x, y, &t, LABEL_SIZE, c, HAlign::Center, VAlign::Middle);
        }
    }
    // A pie is one series: every slice, and the labels beside them, belong to series 0.
    ctx.mark_series(from, 0);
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
    let rings: Vec<(usize, &SeriesData, f32, f32)> = data
        .series
        .iter()
        .take(nser)
        .enumerate()
        .filter_map(|(si, s)| {
            let outer = (r - (nser - 1 - si) as f32 * band).min(r);
            let inner = (r - (nser - si) as f32 * band).max(ri);
            (outer - inner >= 1.0).then_some((si, s, outer, inner))
        })
        .collect();
    let mut budget = MAX_WEDGES;
    let mut band_budget = MAX_GRADIENT_WEDGE_BANDS;
    let mut labels: Vec<(f32, f32, PointLabel<'_>, Rgba, Rgba)> = Vec::new();
    for (k, (si, s, outer, inner)) in rings.iter().enumerate() {
        let from = ctx.out.len();
        // The white separator is 1.5 units wide, wider than a one-pixel band: on a thin ring it
        // would paint over the fill of this ring and its neighbour, so such rings keep only fill.
        let stroke = if outer - inner > 1.0 { Some((WHITE, 1.5)) } else { None };
        let ring = Ring { cx, cy, outer: *outer, inner: *inner, stroke };
        let vals: Vec<f64> = s.values.iter().take(MAX_CATS).map(|v| v.map(f64::abs).unwrap_or(0.0)).collect();
        let cap = (budget / (rings.len() - k)).max(1);
        let slices = largest_slices(&vals, cap);
        let total: f64 = slices.iter().map(|(_, v)| *v).sum();
        if !(total.is_finite() && total > 0.0) {
            continue;
        }
        let n = slices.len();
        budget = budget.saturating_sub(n);
        let fx = chart.format.series.get(si).map(|f| &f.effects);
        let mut a = start;
        for (j, v) in slices {
            let sweep = (v / total) as f32 * TAU;
            if sweep > 1e-4 {
                let (fill, stroke) = points::point_fill(chart, *si, j, point_color(data, j), stroke);
                let picture = slice_picture(chart, *si, j);
                let pattern = slice_pattern(chart, *si, j);
                let requested = slice_gradient(chart, *si, j);
                let gradient = if picture.is_some() || pattern.is_some() { None } else { wedge_gradient(requested) };
                // Past the shared band budget the slice keeps the gradient's midpoint colour
                // instead of reverting to the palette fill.
                let fill = match (gradient, requested) {
                    (None, Some(g)) => fill::mid_color(g),
                    _ => fill,
                };
                let label_fill = pattern.and_then(pattern::mid_color).or_else(|| gradient.map(fill::mid_color)).unwrap_or(fill);
                wedge(ctx, &Ring { stroke, ..ring }, a, sweep, fill, picture, gradient, pattern, fx, &mut band_budget);
                if chart.data_labels
                    && n <= MAX_LABELS
                    && let Some(mut label) = point_label(
                        chart,
                        *si,
                        j,
                        s.values.get(j).copied().flatten().unwrap_or(0.0),
                        (s.source_number_format(j), &s.name, Some(&cat_label(data, j)), Some(v / total)),
                    )
                {
                    let mid = a + sweep / 2.0;
                    let base = (outer + inner) / 2.0;
                    let (rr, color) = match label.position {
                        Some("outsideEnd") => (*outer + 6.0, TEXT),
                        Some("insideEnd") => (*outer - (*outer - *inner) * 0.15, on(label_fill)),
                        _ => (base, on(label_fill)),
                    };
                    let room = sweep * base;
                    if label.position == Some("outsideEnd") {
                        if let Some((text, x, y)) = fit_outside_label(ctx, &label, (cx + rr * mid.sin(), cy - rr * mid.cos()), area) {
                            label.text = text;
                            labels.push((x, y, label, color, label_fill));
                        }
                    } else {
                        let budget = room.max(*outer - *inner);
                        label.text = ctx.fit_label(&label, LABEL_SIZE, budget);
                        if ctx.label_width(&label, LABEL_SIZE) <= budget && room >= LABEL_SIZE {
                            labels.push((cx + rr * mid.sin(), cy - rr * mid.cos(), label, color, label_fill));
                        }
                    }
                }
            }
            a += sweep;
        }
        ctx.mark_series(from, *si);
    }
    for (x, y, label, c, key) in labels {
        ctx.data_label_point(x, y, &label, LABEL_SIZE, c, HAlign::Center, VAlign::Middle, key);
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
    let from = ctx.out.len();
    for (j, v, b) in squarify(&items, area) {
        let fill = point_color(data, j);
        ctx.rect(b.x, b.y, b.w, b.h, fill, Some((WHITE, 1.5)));
        let cat_size = ctx.font_size("x_axis", LABEL_SIZE);
        let cat_style = ctx.format.text_style("x_axis");
        if b.w > 24.0 && b.h > cat_size * 1.6 {
            let painted = cat_label(data, j);
            let painted = if cat_style.caps.unwrap_or(false) { painted.to_uppercase() } else { painted };
            let name = ctx.fit_styled(&painted, cat_size, b.w - 8.0, cat_style.bold.unwrap_or(false), &cat_style);
            ctx.text_role("x_axis", b.x + 4.0, b.y + 4.0, &name, cat_size, on(fill), HAlign::Left, VAlign::Top);
            if chart.data_labels
                && let Some(mut label) = point_label(chart, 0, j, v, (s.source_number_format(j), &s.name, Some(&cat_label(data, j)), None))
            {
                // Check the painted label, not the default font: a styled label is taller and
                // wider than LABEL_SIZE, and a backdrop adds its own padding. The value starts
                // below the category as painted, not below the default font's line height.
                let (_, size, _, _) = ctx.label_paint(&label, LABEL_SIZE);
                let backdrop = label.fill.is_some() || chart.format.data_label_options.as_ref().is_some_and(|options| !options.fill.is_default());
                let painted_h = size * 1.3 + if backdrop { 2.0 } else { 0.0 };
                let top = 4.0 + cat_size * 1.4;
                if b.h > top + painted_h {
                    label.text = ctx.fit_label(&label, LABEL_SIZE, b.w - 8.0);
                    if ctx.label_width(&label, LABEL_SIZE) <= b.w - 8.0 {
                        ctx.data_label_point(b.x + 4.0, b.y + top, &label, LABEL_SIZE, on(fill), HAlign::Left, VAlign::Top, fill);
                    }
                }
            }
        }
    }
    ctx.mark_series(from, 0);
}

// ---------------------------------------------------------------- radar

pub(super) fn radar(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let ncat = data.categories.len().max(data.series.iter().map(|s| s.values.len()).max().unwrap_or(0)).min(1000);
    if ncat == 0 {
        return;
    }
    let labels: Vec<String> = (0..ncat).map(|j| cat_label(data, j)).collect();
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
            ctx.text_role("y_axis", cx - 3.0, cy - rr, &f.format(t, Some(sc.step)), LABEL_SIZE * 0.9, TEXT, HAlign::Right, VAlign::Middle);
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
        let t = ctx.fit(labels.get(j).map(String::as_str).unwrap_or(""), ctx.font_size("x_axis", LABEL_SIZE), lw.max(20.0));
        ctx.text_role("x_axis", p[0], p[1], &t, LABEL_SIZE, TEXT, align, valign);
    }
    for (si, s) in data.series.iter().enumerate() {
        let from = ctx.out.len();
        let mut pts: Vec<[f32; 2]> = (0..ncat).map(|j| pt(ang(j), sc.frac(s.values.get(j).copied().flatten().unwrap_or(sc.min)) * r)).collect();
        if let Some(p) = pts.first().copied() {
            pts.push(p);
        }
        ctx.line(pts.clone(), s.color, 2.0);
        // Apply the series style to the base radar line before the point overrides, so an
        // explicit point marker/segment survives series styling (e.g. `marker="none"`).
        style_series(ctx, from, chart.format.series.get(&si), s.color);
        // The segment ending at a point takes the point's line colour; a point's own marker is
        // drawn even though the series itself has none.
        for j in 0..ncat {
            if let Some(color) = points::line_color(chart, si, j)
                && let (Some(from), Some(to)) = (pts.get(if j == 0 { ncat - 1 } else { j - 1 }).copied(), pts.get(j).copied())
            {
                ctx.line(vec![from, to], color, 2.0);
            }
        }
        for (j, at) in pts.iter().enumerate().take(ncat) {
            if let Some(m) = points::mark(chart, si, j, 3.5, s.color) {
                points::draw_mark(ctx, *at, &m);
            }
        }
        ctx.mark_series(from, si);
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
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels, &[]),
        &ValAxis { scale: ys, fmt: &f, unit: AxisUnit::of(&chart.format.y_axis, &ys) },
        None,
        false,
        chart,
    );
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
        let from = ctx.out.len();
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
        ctx.mark_series(from, i);
    }
}

// ---------------------------------------------------------------- stock

pub(super) fn stock(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx) {
    let ncat = data.categories.len().max(data.series.iter().map(|s| s.values.len()).max().unwrap_or(0)).min(MAX_CATS);
    if ncat == 0 {
        return;
    }
    let labels: Vec<String> = (0..ncat).map(|j| cat_label(data, j)).collect();
    let Some((lo, hi)) = value_range(data.series.iter().flat_map(|s| s.values.iter().flatten().copied())) else { return };
    let ys = nice_scale(lo, hi, false);
    let f = Fmt::new(data.series.first().map(|s| s.number_format.as_str()).unwrap_or("General"));
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels, &[]),
        &ValAxis { scale: ys, fmt: &f, unit: AxisUnit::of(&chart.format.y_axis, &ys) },
        None,
        false,
        chart,
    );
    if !plot.ok() {
        return;
    }
    // Series indices as Excel orders a stock chart: High-Low-Close, Open-High-Low-Close, or
    // Close alone. They also name the owner of each primitive, so selection can attribute a
    // line or a candle to a series.
    let (open_i, high_i, low_i, close_i) = match data.series.len() {
        0 => return,
        1 => (None, None, None, Some(0)),
        2 => (None, Some(0), Some(1), None),
        3 => (None, Some(0), Some(1), Some(2)),
        _ => (Some(0), Some(1), Some(2), Some(3)),
    };
    let ser = |k: Option<usize>| k.and_then(|k| data.series.get(k));
    let (open, high, low, close) = (ser(open_i), ser(high_i), ser(low_i), ser(close_i));
    let get = |s: Option<&SeriesData>, j: usize| s.and_then(|s| s.values.get(j).copied().flatten());
    let cw = plot.w / ncat as f32;
    let tick = (cw * 0.25).max(1.0);
    let vy = |v: f64| plot.bottom() - ys.frac(v) * plot.h;
    for j in 0..ncat {
        let c = plot.x + (j as f32 + 0.5) * cw;
        if let (Some(h), Some(l)) = (get(high, j), get(low, j)) {
            let from = ctx.out.len();
            ctx.vline(c, vy(h), vy(l), STOCK, 1.25);
            if let Some(i) = high_i.or(low_i) {
                ctx.mark_series(from, i);
            }
        }
        match (get(open, j), get(close, j)) {
            (Some(o), Some(cl)) => {
                let from = ctx.out.len();
                let (yo, yc) = (vy(o), vy(cl));
                let bw = (cw * 0.5).max(1.0);
                let fill = if cl >= o { WHITE } else { STOCK };
                ctx.rect(c - bw / 2.0, yo.min(yc), bw, (yo - yc).abs().max(0.75), fill, Some((STOCK, 1.0)));
                if let Some(i) = close_i.or(open_i) {
                    ctx.mark_series(from, i);
                }
            }
            (None, Some(cl)) => {
                let from = ctx.out.len();
                if high.is_some() {
                    ctx.hline(c, c + tick, vy(cl), STOCK, 1.25);
                } else {
                    ctx.out.push(Prim::Circle { cx: c, cy: vy(cl), r: 2.5, fill: Some(STOCK), stroke: None });
                }
                if let Some(i) = close_i {
                    ctx.mark_series(from, i);
                }
            }
            _ => {}
        }
    }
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
