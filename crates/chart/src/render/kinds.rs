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
        &ValAxis { scale: ys, fmt: &fc, unit: AxisUnit::of(&chart.format.y_axis) },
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
        if chart.data_labels {
            if chart.format.data_label_options.is_none() && chart.format.series.get(&0).is_none_or(|s| s.label_points.is_empty()) {
                // Without options a histogram's labels are the raw counts, not series-formatted.
                ctx.data_label(x + cw / 2.0, top - 2.0, &c.to_string(), LABEL_SIZE, TEXT, HAlign::Center, VAlign::Bottom);
            } else if let Some(label) = point_label(chart, 0, b, *c as f64, "General", &s.name, labels.get(b).map(String::as_str), None) {
                ctx.data_label_point(x + cw / 2.0, top - 2.0, &label, LABEL_SIZE, TEXT, HAlign::Center, VAlign::Bottom, s.color);
            }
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
        &ValAxis { scale: ys, fmt: &value_fmt, unit: AxisUnit::of(&chart.format.y_axis) },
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
    let mut pts = Vec::with_capacity(n);
    let mut cum = 0.0;
    for (j, v) in vals.iter().enumerate() {
        let x = plot.x + (j as f32 + 0.5) * cw;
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
        &ValAxis { scale: ys, fmt: &f, unit: AxisUnit::of(&chart.format.y_axis) },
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
            && let Some(label) =
                point_label(chart, 0, j, if *kind == 0 { *t } else { t - b }, &s.number_format, &s.name, labels.get(j).map(String::as_str), None)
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
                if let Some(label) = point_label(chart, 0, j, value, &s.number_format, &s.name, labels.get(j).map(String::as_str), None) {
                    // Measure the style the label actually paints with (caps, size, weight, family
                    // and legend key), not the default size, so a large label that spills off the
                    // dark bar keeps the readable chart-background colour.
                    let style = ctx.label_style(Some(&label));
                    let size = style.size.unwrap_or(LABEL_SIZE);
                    let bold = style.bold.unwrap_or(false);
                    let shown = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
                    let key = if label.legend_key { (size * 0.85).max(1.0) + 2.0 } else { 0.0 };
                    let color = if ctx.tw_weight_font(&shown, size, bold, style.name.as_deref()) + key + 4.0 <= bw { on(s.color) } else { TEXT };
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
    // The clip is only needed by the picture path; ordinary slices skip the outline trigonometry.
    let picture_prims = picture.and_then(|p| {
        let mut clip = wedge_outline(cx, cy, outer, inner, start, a1);
        clip.pop();
        let rect = fill::polygon_rect(&clip)?;
        // A valid crop at a zero tile scale yields an empty picture layer, not a fallback fill.
        fill::picture_prims(rect, p, Some(&clip), &mut ctx.image_tiles)
    });
    let pattern = pattern.filter(|p| pattern::renderable(p));
    let pattern_prims = if picture_prims.is_none() {
        pattern.and_then(|p| pattern::wedge_prims(cx, cy, outer, inner, start, sweep, p, &mut ctx.pattern_left))
    } else {
        None
    };
    let bands = if picture_prims.is_some() || pattern.is_some() {
        None
    } else {
        gradient.and_then(|g| fill::wedge_bands(cx, cy, outer, inner, start, sweep, g))
    };
    // Backdrop effects need the gradient's midpoint even when its bands paint: picture and pattern
    // precedence still win, then the gradient, then the solid fill.
    let fill = if picture_prims.is_some() {
        fill
    } else if let Some(p) = pattern {
        pattern::mid_color(p).unwrap_or(fill)
    } else {
        gradient.map_or(fill, fill::mid_color)
    };
    let shape = effects::Shape::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1 };
    if let Some(fx) = fx {
        ctx.out.extend(effects::backdrop(&shape, fill, fx, &mut ctx.raster, false));
    }
    if let Some(prims) = picture_prims {
        ctx.extend_tiles(prims);
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx, &mut ctx.raster, effects::FillFilter::Skipped));
        }
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        return;
    }
    if let Some(prims) = pattern_prims {
        ctx.out.extend(prims);
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx, &mut ctx.raster, effects::FillFilter::Skipped));
        }
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        return;
    }
    if let Some(bands) = bands {
        ctx.out.extend(bands);
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx, &mut ctx.raster, effects::FillFilter::Skipped));
        }
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        return;
    }
    // A slice that starts past 12 o'clock still has to be split against 12 o'clock, not against
    // its unwrapped start: otherwise the half after TAU is drawn from 0 over its neighbours.
    let mut soft_edge_applied = false;
    let filtered = fx.and_then(|fx| effects::filtered_fill(&shape, fill, fx, &mut ctx.raster, &mut soft_edge_applied));
    let fill_filter = if soft_edge_applied {
        effects::FillFilter::Rasterised { soft_edge: true }
    } else if filtered.is_some() {
        effects::FillFilter::Rasterised { soft_edge: false }
    } else {
        effects::FillFilter::Unavailable
    };
    if a1 <= TAU {
        if fx.is_none() {
            ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1, fill, stroke });
            return;
        }
        if let Some(prim) = filtered {
            ctx.out.push(prim);
        } else {
            // The outline is a separate primitive so the effect overlay cannot paint over it.
            ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1, fill, stroke: None });
        }
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, fill, fx, &mut ctx.raster, fill_filter));
        }
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
        }
        return;
    }
    // The halves are filled without a stroke: each would outline its own radial edge at 12
    // o'clock, painting the white separator straight through the slice.
    if let Some(prim) = filtered {
        ctx.out.push(prim);
    } else {
        ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: start, a1: TAU, fill, stroke: None });
        ctx.out.push(Prim::Wedge { cx, cy, r_outer: outer, r_inner: inner, a0: 0.0, a1: a1 - TAU, fill, stroke: None });
    }
    if let Some(fx) = fx {
        ctx.out.extend(effects::overlay(&shape, fill, fx, &mut ctx.raster, fill_filter));
    }
    if let Some((color, width)) = stroke {
        ctx.out.push(Prim::Line { pts: wedge_outline(cx, cy, outer, inner, start, a1), color, width, dash: false });
    }
}

/// Bands pie/doughnut slices may spend on point gradients; beyond it the slices keep the
/// gradient's midpoint colour, keeping the primitive list bounded.
const MAX_GRADIENT_WEDGE_BANDS: usize = 4096;

/// Places an `outsideEnd` label inside `area`: shorten its text to the room on its side of the
/// chart and keep the anchored text box within the boundary, measuring at the size and weight
/// the label is actually drawn with and leaving room for its legend-key swatch. The inside-label
/// fit rule is unchanged, and a label with no position never reaches here.
#[allow(clippy::too_many_arguments)]
fn fit_outside_label(
    ctx: &Ctx,
    text: &str,
    size: f32,
    bold: bool,
    legend_key: bool,
    family: Option<&str>,
    (x, y): (f32, f32),
    area: Bx,
) -> (String, f32, f32) {
    let room = if x >= area.cx() { area.right() - x } else { x - area.x };
    let key = if legend_key { (size * 0.85).max(1.0) + 2.0 } else { 0.0 };
    let text = ctx.fit_weight_font(text, size, (2.0 * room - 6.0 - 2.0 * key).max(0.0), bold, family);
    let half = ctx.tw_weight_font(&text, size, bold, family) / 2.0 + 1.0 + key / 2.0;
    let x = if area.w > 2.0 * half { x.clamp(area.x + half, area.right() - half) } else { area.cx() };
    let y = if area.h > 2.0 * size { y.clamp(area.y + size, area.bottom() - size) } else { area.cy() };
    (text, x, y)
}

/// A point's renderable gradient when the shared band budget still affords it.
fn wedge_gradient<'a>(gradient: Option<&'a gridcraft_model::ChartGradient>, budget: &mut usize) -> Option<&'a gridcraft_model::ChartGradient> {
    let gradient = gradient.filter(|g| fill::renderable(g))?;
    if *budget < fill::BANDS {
        return None;
    }
    *budget -= fill::BANDS;
    Some(gradient)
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
            let point_gradient = points::point(chart, 0, j).and_then(|p| p.gradient.as_ref()).filter(|g| fill::renderable(g));
            let gradient = if picture.is_some() || pattern.is_some() { None } else { wedge_gradient(point_gradient, &mut band_budget) };
            // Past the shared band budget the slice still keeps the gradient's midpoint colour.
            let fill = match (gradient, point_gradient) {
                (None, Some(g)) => fill::mid_color(g),
                _ => fill,
            };
            let label_fill = pattern.and_then(pattern::mid_color).or_else(|| gradient.map(fill::mid_color)).unwrap_or(fill);
            wedge(ctx, &Ring { cx, cy, outer: r, inner: ri, stroke }, a, sweep, fill, picture, gradient, pattern, fx);
            if (chart.data_labels || names) && vals.len() <= MAX_LABELS {
                let mut label = if names {
                    None
                } else {
                    let value = s.values.get(j).copied().flatten().unwrap_or(0.0);
                    point_label(chart, 0, j, value, &s.number_format, &s.name, Some(&cat_label(data, j)), Some(*v / total))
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
                    // Resolve the effective label style once, so inside and outside fit checks use
                    // the same size, weight and family the label primitive paints. Series names
                    // (`names`) are painted through the `x_axis` role, so they measure with it.
                    let style = label
                        .as_ref()
                        .map_or_else(|| ctx.format.text_style(if names { "x_axis" } else { "data_labels" }), |l| ctx.label_style(Some(l)));
                    let size = style.size.unwrap_or(LABEL_SIZE);
                    let (t, x, y) = if outside {
                        let t = if style.caps.unwrap_or(false) { t.to_uppercase() } else { t };
                        let key = label.as_ref().is_some_and(|l| l.legend_key);
                        let (text, x, y) = fit_outside_label(
                            ctx,
                            &t,
                            size,
                            style.bold.unwrap_or(false),
                            key,
                            style.name.as_deref(),
                            (cx + rr * mid.sin(), cy - rr * mid.cos()),
                            area,
                        );
                        // The label primitive renders `label.text`, not the measured copy.
                        if let Some(label) = label.as_mut() {
                            label.text = text.clone();
                        }
                        (text, x, y)
                    } else {
                        (t, cx + rr * mid.sin(), cy - rr * mid.cos())
                    };
                    if outside
                        || (ctx.tw_weight_font(&t, size, style.bold.unwrap_or(false), style.name.as_deref()) <= room.max(r - ri) && room >= size)
                    {
                        labels.push((x, y, label, t, color, label_fill));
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
    let mut labels: Vec<(f32, f32, PointLabel<'_>, usize, Rgba, Rgba)> = Vec::new();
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
                let gradient = if picture.is_some() || pattern.is_some() {
                    None
                } else {
                    wedge_gradient(points::point(chart, *si, j).and_then(|p| p.gradient.as_ref()), &mut band_budget)
                };
                // Past the band budget the slice keeps the gradient's midpoint colour, as pie does.
                let fill = gradient.map(fill::mid_color).unwrap_or(fill);
                let label_fill = pattern.and_then(pattern::mid_color).or_else(|| gradient.map(fill::mid_color)).unwrap_or(fill);
                wedge(ctx, &Ring { stroke, ..ring }, a, sweep, fill, picture, gradient, pattern, fx);
                if chart.data_labels
                    && n <= MAX_LABELS
                    && let Some(mut label) = point_label(
                        chart,
                        *si,
                        j,
                        s.values.get(j).copied().flatten().unwrap_or(0.0),
                        &s.number_format,
                        &s.name,
                        Some(&cat_label(data, j)),
                        Some(v / total),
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
                        let style = ctx.label_style(Some(&label));
                        let size = style.size.unwrap_or(LABEL_SIZE);
                        let text_in = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
                        let (text, x, y) = fit_outside_label(
                            ctx,
                            &text_in,
                            size,
                            style.bold.unwrap_or(false),
                            label.legend_key,
                            style.name.as_deref(),
                            (cx + rr * mid.sin(), cy - rr * mid.cos()),
                            area,
                        );
                        label.text = text;
                        labels.push((x, y, label, *si, color, label_fill));
                    } else {
                        let style = ctx.label_style(Some(&label));
                        let size = style.size.unwrap_or(LABEL_SIZE);
                        let bold = style.bold.unwrap_or(false);
                        let shown = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
                        let key = if label.legend_key { size * 0.85 + 2.0 } else { 0.0 };
                        if ctx.tw_weight(&shown, size, bold) + key <= room.max(outer - inner) && room >= size {
                            labels.push((cx + rr * mid.sin(), cy - rr * mid.cos(), label, *si, color, label_fill));
                        }
                    }
                }
            }
            a += sweep;
        }
        ctx.mark_series(from, *si);
    }
    for (x, y, label, si, c, key) in labels {
        // Each deferred label gets its own ownership range; the ring ranges all closed before
        // these primitives were emitted.
        let from = ctx.out.len();
        ctx.data_label_point(x, y, &label, LABEL_SIZE, c, HAlign::Center, VAlign::Middle, key);
        ctx.mark_series(from, si);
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
        let fill = super::points::point_fill(chart, 0, j, point_color(data, j), None).0;
        ctx.rect(b.x, b.y, b.w, b.h, fill, Some((WHITE, 1.5)));
        if b.w > 24.0 && b.h > LABEL_SIZE * 1.6 {
            let name = ctx.fit(&cat_label(data, j), ctx.font_size("x_axis", LABEL_SIZE), b.w - 8.0);
            ctx.text_role("x_axis", b.x + 4.0, b.y + 4.0, &name, LABEL_SIZE, on(fill), HAlign::Left, VAlign::Top);
            if chart.data_labels
                && let Some(mut label) = point_label(chart, 0, j, v, &s.number_format, &s.name, Some(&cat_label(data, j)), None)
            {
                let style = ctx.label_style(Some(&label));
                let size = style.size.unwrap_or(LABEL_SIZE);
                let bold = style.bold.unwrap_or(false);
                let shown = if style.caps.unwrap_or(false) { label.text.to_uppercase() } else { label.text.clone() };
                let key = if label.legend_key { size * 0.85 + 2.0 } else { 0.0 };
                if b.h > size * 3.2 {
                    label.text = ctx.fit_weight_font(&shown, size, (b.w - 8.0 - key).max(0.0), bold, style.name.as_deref());
                    ctx.data_label_point(b.x + 4.0, b.y + 4.0 + size * 1.4, &label, size, on(fill), HAlign::Left, VAlign::Top, fill);
                }
            }
        }
    }
    ctx.mark_series(from, 0);
}

// ---------------------------------------------------------------- radar

/// Draws the base radar ring, omitting segments ending at a point with its own line format:
/// those are drawn once by the point-override pass instead of blending over the base stroke.
fn radar_base_lines(ctx: &mut Ctx, chart: &Chart, si: usize, pts: &[[f32; 2]], ncat: usize, color: Rgba) {
    let overridden = |j: usize| points::point(chart, si, j).is_some_and(|point| point.line_color.is_some() || point.line_width.is_some());
    if !(0..ncat).any(overridden) {
        ctx.line(pts.to_vec(), color, 2.0);
        return;
    }
    let Some(start) = (0..ncat).find(|&j| overridden(j)).map(|j| (j + 1) % ncat) else { return };
    let mut run: Vec<[f32; 2]> = Vec::new();
    for k in 0..ncat {
        let j = (start + k) % ncat;
        if overridden(j) {
            if run.len() >= 2 {
                ctx.line(std::mem::take(&mut run), color, 2.0);
            }
            run.clear();
            continue;
        }
        let prev = if j == 0 { ncat - 1 } else { j - 1 };
        if run.is_empty() {
            run.push(pts[prev]);
        }
        run.push(pts[j]);
    }
    if run.len() >= 2 {
        ctx.line(run, color, 2.0);
    }
}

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
        // Segments ending at a point with its own line format are excluded from the base
        // geometry, so the point's resolved segment replaces them instead of blending over them.
        radar_base_lines(ctx, chart, si, &pts, ncat, s.color);
        // The base radar line takes the series line style before point-specific segments and
        // markers, so point format still wins over the series style.
        style_series(ctx, from, chart.format.series.get(&si), s.color);
        // Markers are already resolved (marker fill and border): draw them after the style pass so
        // the series area fill override cannot recolour a polygon marker, and so point
        // replacements follow it.
        if let Some(m) = points::base_mark(chart, si, 3.5, s.color) {
            for at in pts.iter().take(ncat) {
                points::draw_mark(ctx, *at, &m);
            }
        }
        // The segment ending at a point takes the point's line style, but only when the series
        // draws a line at all; a point's own marker stays independent.
        let series_style = chart.format.series.get(&si);
        if !series_style.is_some_and(|style| style.no_line) {
            let base_color = series_style.and_then(|style| style.line_color).unwrap_or(s.color);
            let base_width = series_style.and_then(|style| style.line_width).unwrap_or(2.0);
            let dashed = series_style.is_some_and(|style| style.dashed);
            for j in 0..ncat {
                let Some(point) = points::point(chart, si, j) else { continue };
                if point.line_color.is_none() && point.line_width.is_none() {
                    continue;
                }
                let width = point.line_width.unwrap_or(base_width);
                // A zero-width segment resolves to no stroke at all, like `Ctx::line`.
                if width <= 0.0 {
                    continue;
                }
                if let (Some(from), Some(to)) = (pts.get(if j == 0 { ncat - 1 } else { j - 1 }).copied(), pts.get(j).copied()) {
                    ctx.out.push(Prim::Line { pts: vec![from, to], color: point.line_color.unwrap_or(base_color), width, dash: dashed });
                }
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
        &ValAxis { scale: ys, fmt: &f, unit: AxisUnit::of(&chart.format.y_axis) },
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
        &ValAxis { scale: ys, fmt: &f, unit: AxisUnit::of(&chart.format.y_axis) },
        None,
        false,
        chart,
    );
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
    for j in 0..ncat {
        let c = plot.x + (j as f32 + 0.5) * cw;
        if let (Some(h), Some(l)) = (get(high, j), get(low, j)) {
            ctx.vline(c, vy(h), vy(l), STOCK, 1.25);
        }
        match (get(open, j), get(close, j)) {
            (Some(o), Some(cl)) => {
                let (yo, yc) = (vy(o), vy(cl));
                let bw = (cw * 0.5).max(1.0);
                let fill = if cl >= o { WHITE } else { STOCK };
                ctx.rect(c - bw / 2.0, yo.min(yc), bw, (yo - yc).abs().max(0.75), fill, Some((STOCK, 1.0)));
            }
            (None, Some(cl)) => {
                if high.is_some() {
                    ctx.hline(c, c + tick, vy(cl), STOCK, 1.25);
                } else {
                    ctx.out.push(Prim::Circle { cx: c, cy: vy(cl), r: 2.5, fill: Some(STOCK), stroke: None });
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
    fn gradient_wedge_effects_use_the_midpoint_colour() {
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
            image_tiles: super::fill::MAX_DRAWING_IMAGE_TILES,
            pattern_left: super::pattern::MAX_DRAWING_PATTERN_PRIMS,
        };
        let ring = Ring { cx: 100.0, cy: 100.0, outer: 80.0, inner: 0.0, stroke: None };
        let gradient = gridcraft_model::ChartGradient::two_stop([255, 0, 0, 255], [255, 0, 0, 255]);
        let fx = gridcraft_model::ChartEffects {
            reflection: Some(gridcraft_model::ChartReflection {
                start_alpha: Some(100),
                end_alpha: Some(100),
                distance: Some(2.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        wedge(&mut ctx, &ring, 0.0, std::f32::consts::PI, [0, 0, 255, 255], None, Some(&gradient), None, Some(&fx));
        let first = ctx.out.first().expect("reflection strips precede the gradient bands");
        let Prim::Polygon { fill, .. } = first else { panic!("reflection strip is a polygon: {first:?}") };
        assert_eq!(&fill[..3], &[255, 0, 0], "automatic reflection colour follows the gradient midpoint: {fill:?}");
        // Reflection strips lie below the wedge (y > 180); band polygons lie inside the original
        // right-half sector, so their presence proves the gradient itself still paints.
        let bands = ctx
            .out
            .iter()
            .skip(1)
            .filter(|p| {
                matches!(p, Prim::Polygon { pts, fill, .. }
                    if fill[..3] == [255, 0, 0]
                        && pts.iter().all(|q| q[0] >= 99.5 && (q[0] - 100.0).powi(2) + (q[1] - 100.0).powi(2) <= 80.5 * 80.5))
            })
            .count();
        assert!(bands > 0, "the gradient bands still paint inside the wedge: {} prims", ctx.out.len());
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
