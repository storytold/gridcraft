use super::effects;
use super::fill;
use super::frame::{AxisUnit, Bx, CatAxis, ValAxis, frame, on, value_range};
use super::legend::cat_label;
use super::lines::{
    AreaStyle, MarkerBudget, MarkerStyle, draw_area_run, draw_base_markers, draw_clipped_runs, draw_point_markers, draw_point_segments, inside_plot,
    style_series,
};
use super::pattern;
use super::points;
use super::trend::{draw_trend_labels, draw_trendlines, max_backward, max_forward, max_forward_slots, supports_trendline};
use super::{
    Chart, ChartData, ChartKind, Ctx, Fmt, HAlign, LABEL_SIZE, MAX_CATS, MAX_LABELS, MAX_MARKERS, MIN_BAR_PX, PointLabel, Prim, Rgba, Scale,
    SeriesData, TEXT, VAlign, WHITE, clean, configured_scale, fixed_scale, nice_scale, point_label,
};

// ---------------------------------------------------------------- cartesian (column/bar/line/area/combo)

/// Bands one bar series may spend on gradients; past this its remaining bars use the solid
/// midpoint colour, keeping the primitive list bounded for charts with many wide bars.
const MAX_GRADIENT_BAR_BANDS: usize = 4096;

/// `gradient` when the remaining band budget can afford its bands, else `None` (the bar keeps the
/// gradient's midpoint colour). Consumes the bands from `budget` on success.
fn band<'a>(gradient: &'a gridcraft_model::ChartGradient, budget: &mut usize) -> Option<&'a gridcraft_model::ChartGradient> {
    if *budget < fill::BANDS {
        return None;
    }
    *budget -= fill::BANDS;
    Some(gradient)
}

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

/// Whether a line-series kind or an explicit series marker override requests point markers.
fn has_markers(chart: &Chart, series: usize, kind: ChartKind) -> bool {
    // Scatter charts draw a default marker for every point; an explicit `marker="none"` is
    // applied by `marker_visible`, and a point fill override is meaningless unless the marker
    // counts as visible here.
    matches!(kind, ChartKind::LineMarkers | ChartKind::LineStacked100Markers | ChartKind::Scatter | ChartKind::ScatterLines)
        || chart.format.series.get(&series).is_some_and(|style| style.marker.is_some())
}

/// The marker rule the plot uses, also used to decide whether a legend swatch gets a marker:
/// an explicit `marker="none"` never draws one even on a marker kind.
pub(super) fn marker_visible(chart: &Chart, series: usize, kind: ChartKind) -> bool {
    has_markers(chart, series, kind) && chart.format.series.get(&series).is_none_or(|s| s.marker.as_deref() != Some("none"))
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

/// A bar's outline, omitted when the bar is no wider/taller than the stroke so the fill stays visible.
fn edge(stroke: Option<(Rgba, f32)>, w: f32, h: f32) -> Option<(Rgba, f32)> {
    stroke.filter(|(_, sw)| w > *sw && h > *sw)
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
    group_width: f32,
    separation: f32,
}

impl BarSink {
    /// Creates a bar emitter for series slot `k` of `nslots`.
    #[allow(clippy::too_many_arguments)]
    fn new(bw: f32, horizontal: bool, color: Rgba, stroke: Option<(Rgba, f32)>, nslots: f32, k: f32, group_width: f32, separation: f32) -> Self {
        BarSink { run: None, bw, horizontal, color, stroke, nslots, k, group_width, separation }
    }
    /// Start of this series' slot along the category axis, for the category centered at `c`.
    fn pos(&self, c: f32) -> f32 {
        if self.horizontal {
            c + self.group_width / 2.0 - self.bw - self.k * self.separation * self.bw
        } else {
            c - self.group_width / 2.0 + self.k * self.separation * self.bw
        }
    }
    /// This series' strip of a pixel column (offset, length) when the columns hold several
    /// clustered series, in the direction the slots run. Derived from the same slot geometry as
    /// [`Self::pos`], so a configured overlap keeps coincident slots coincident here too.
    fn band(&self) -> Option<(f32, f32)> {
        (self.nslots > 1.0 && self.group_width > 0.0).then(|| {
            let start = if self.horizontal { (self.nslots - 1.0 - self.k) * self.separation * self.bw } else { self.k * self.separation * self.bw };
            (start / self.group_width, self.bw / self.group_width)
        })
    }
    /// Draws the bar at category center `c` spanning `lo..lo + len` on the value axis, or, when
    /// `merge` is set, adds it to the current run.
    fn bar(&mut self, ctx: &mut Ctx, merge: bool, c: f32, lo: f32, len: f32) {
        let pos = self.pos(c);
        let band = self.band();
        if !merge {
            let (x, y, w, h) = if self.horizontal { (lo, pos, len, self.bw) } else { (pos, lo, self.bw, len) };
            ctx.rect(x, y, w, h, self.color, edge(self.stroke, w, h));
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

fn axis_scales(
    chart: &Chart,
    horizontal: bool,
    data: &ChartData,
    fams: &[Fam],
    sec: &[bool],
    spans: &[Vec<Option<(f64, f64)>>],
) -> Vec<(Scale, Fmt, AxisUnit)> {
    // Axis scales.
    let mut axes: Vec<(Scale, Fmt, AxisUnit)> = Vec::new();
    for axis in [false, true] {
        let members: Vec<usize> = (0..data.series.len()).filter(|i| sec.get(*i).copied().unwrap_or(false) == axis).collect();
        if members.is_empty() {
            continue;
        }
        let force_zero = members.iter().any(|i| fams.get(*i).is_some_and(|f| !is_line(*f)));
        let all100 = members.iter().all(|i| fams.get(*i).is_some_and(|f| is_100(*f)));
        let range = value_range(members.iter().flat_map(|i| {
            let line = fams.get(*i).is_some_and(|f| is_line(*f));
            // Lines contribute only their top value, bars both ends (no per-point `Vec`).
            spans.get(*i).into_iter().flatten().flatten().flat_map(move |(b, t)| [*b, *t].into_iter().skip(usize::from(line)))
        }));
        let (mut lo, hi) = range.unwrap_or((0.0, 0.0));
        let primary_options = if horizontal { &chart.format.x_axis } else { &chart.format.y_axis };
        if !axis && primary_options.logarithmic {
            // A zero endpoint must not force a logarithmic decade derived from hi / 1000: use
            // the smallest positive plotted value, as the scatter path does.
            if let Some(positive) = members
                .iter()
                .filter_map(|i| spans.get(*i))
                .flatten()
                .flatten()
                .flat_map(|(b, t)| [*b, *t])
                .filter(|v| v.is_finite() && *v > 0.0)
                .min_by(f64::total_cmp)
            {
                lo = positive;
            }
        }
        let (scale, fmt) = if all100 {
            (fixed_scale(if lo < -1e-9 { -1.0 } else { 0.0 }, if hi > 1e-9 || lo >= -1e-9 { 1.0 } else { 0.0 }, 0.2), Fmt::new("0%"))
        } else {
            let code = members.first().and_then(|i| data.series.get(*i)).map(|s| s.number_format.as_str()).unwrap_or("General");
            (
                if axis {
                    nice_scale(lo, hi, force_zero)
                } else {
                    configured_scale(lo, hi, force_zero, if horizontal { &chart.format.x_axis } else { &chart.format.y_axis })
                },
                Fmt::new(code),
            )
        };
        let mut scale = if !axis && all100 && primary_options.logarithmic {
            let mut options = primary_options.clone();
            options.minimum = options.minimum.or_else(|| {
                members
                    .iter()
                    .filter_map(|i| spans.get(*i))
                    .flatten()
                    .flatten()
                    .flat_map(|(bottom, top)| [*bottom, *top])
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .min_by(f64::total_cmp)
            });
            configured_scale(scale.min, scale.max, false, &options)
        } else if !axis && all100 && (primary_options.minimum.is_some() || primary_options.maximum.is_some()) {
            configured_scale(scale.min, scale.max, false, primary_options)
        } else {
            scale
        };
        if !axis
            && all100
            && let Some(step) = primary_options.major_unit.filter(|v| v.is_finite() && *v > 0.0)
        {
            scale.step = step;
        }
        if !axis {
            scale.reversed = primary_options.reversed;
        }
        let fmt = if !axis { primary_options.number_format.as_deref().map(Fmt::new).unwrap_or(fmt) } else { fmt };
        let unit = if axis { AxisUnit::NONE } else { AxisUnit::of(primary_options, &scale) };
        axes.push((scale, fmt, unit));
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

/// Renders Cartesian column, bar, line, area, and combination charts.
///
/// Resolves series families and their axes, calculates stacking and
/// category positions, and draws the corresponding primitives.
/// Explicit chart style 9 adds white outlines to column and bar
/// rectangles, including stacked and 100%-stacked variants, and series
/// formats override line width, colour, smoothing and point markers.
fn reversed_categories(chart: &Chart, horizontal: bool) -> bool {
    if horizontal {
        chart.format.y_axis.reversed
    } else {
        chart.format.x_axis.reversed && !matches!(chart.kind, ChartKind::Histogram | ChartKind::Waterfall | ChartKind::BoxWhisker | ChartKind::Stock)
    }
}

/// Geometry shared by the per-series drawing passes of a Cartesian chart.
#[derive(Clone, Copy)]
struct SeriesGeom {
    plot: Bx,
    horizontal: bool,
    /// The category axis runs from the last category to the first.
    reverse: bool,
    ncat_slots: usize,
    cw: f32,
    bw: f32,
    group_width: f32,
    separation: f32,
    nslots: f32,
    labels_on: bool,
    /// Explicit Excel chart style (style 9 outlines columns and bars in white).
    style: u32,
}

/// Category center along the category axis, honouring a reversed axis.
fn cat_center(g: &SeriesGeom, j: usize) -> f32 {
    let j = if g.reverse { g.ncat_slots - 1 - j } else { j };
    if g.horizontal { g.plot.bottom() - (j as f32 + 0.5) * g.cw } else { g.plot.x + (j as f32 + 0.5) * g.cw }
}

/// Value position along the value axis; a non-positive value on a logarithmic axis is NaN.
fn val_pos(v: f64, sc: &Scale, g: &SeriesGeom) -> f32 {
    let v = if sc.logarithmic && v <= 0.0 { f64::NAN } else { v };
    let f = sc.frac(v).clamp(0.0, 1.0);
    if g.horizontal { g.plot.x + f * g.plot.w } else { g.plot.bottom() - f * g.plot.h }
}

/// Unclamped value position: area geometry uses the raw fraction and is clipped to the plot
/// afterwards, so a boundary crossing keeps the segment's true slope instead of flattening at
/// the first out-of-range category. The fraction is bounded so wild values stay finite.
fn val_pos_raw(v: f64, sc: &Scale, g: &SeriesGeom) -> f32 {
    let v = if sc.logarithmic && v <= 0.0 { f64::NAN } else { v };
    let f = sc.frac_raw(v).clamp(-1e6, 1e6) as f32;
    if g.horizontal { g.plot.x + f * g.plot.w } else { g.plot.bottom() - f * g.plot.h }
}

/// Clips an area run's top/base polylines (x-monotone, same x positions) to the horizontal band
/// `[ymin, ymax]`, inserting the crossing points so the visible edge keeps its slope. Points outside
/// are clamped onto the band boundary.
fn clip_area_run(top: &mut Vec<[f32; 2]>, base: &mut Vec<[f32; 2]>, ymin: f32, ymax: f32) {
    let n = top.len().min(base.len());
    top.truncate(n);
    base.truncate(n);
    if n == 0 {
        return;
    }
    let lo = f64::from(ymin);
    let hi = f64::from(ymax);
    let mut samples: Vec<(f32, f64, f64)> = (0..n).map(|i| (top[i][0], f64::from(top[i][1]), f64::from(base[i][1]))).collect();
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    if samples.iter().all(|s| (lo..=hi).contains(&s.1) && (lo..=hi).contains(&s.2)) {
        return;
    }
    let mut xs: Vec<f32> = samples.iter().map(|s| s.0).collect();
    for seg in samples.windows(2) {
        for (y0, y1) in [(seg[0].1, seg[1].1), (seg[0].2, seg[1].2)] {
            for bound in [lo, hi] {
                if (y0 - bound) * (y1 - bound) < 0.0 {
                    let t = (bound - y0) / (y1 - y0);
                    xs.push((f64::from(seg[0].0) + t * f64::from(seg[1].0 - seg[0].0)) as f32);
                }
            }
        }
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    xs.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);
    let sample_at = |x: f32, col: usize| -> f64 {
        if samples.len() == 1 {
            let s = &samples[0];
            return if col == 1 { s.1 } else { s.2 };
        }
        let pos = samples.partition_point(|s| s.0 < x).min(samples.len() - 1);
        let k = pos.saturating_sub(1);
        let (a, b) = (&samples[k], &samples[(k + 1).min(samples.len() - 1)]);
        let (ya, yb) = if col == 1 { (a.1, b.1) } else { (a.2, b.2) };
        if (b.0 - a.0).abs() <= f32::EPSILON {
            ya
        } else {
            let t = f64::from((x - a.0) / (b.0 - a.0));
            ya + t * (yb - ya)
        }
    };
    top.clear();
    base.clear();
    for &x in &xs {
        top.push([x, sample_at(x, 1).clamp(lo, hi) as f32]);
        base.push([x, sample_at(x, 2).clamp(lo, hi) as f32]);
    }
}

/// Draws an area run with the series picture when it has one, else its pattern, else the
/// gradient/solid run.
#[allow(clippy::too_many_arguments)]
fn draw_area_run_pattern(
    ctx: &mut Ctx,
    mut top: Vec<[f32; 2]>,
    mut base: Vec<[f32; 2]>,
    clip_y: Option<(f32, f32)>,
    cw: f32,
    color: Rgba,
    fill: Rgba,
    stroke: Option<(Rgba, f32)>,
    picture: Option<&gridcraft_model::ChartPictureFill>,
    pattern: Option<&gridcraft_model::ChartPattern>,
    gradient: Option<&gridcraft_model::ChartGradient>,
    fx: Option<&gridcraft_model::ChartEffects>,
) {
    if top.len() == 1
        && let (Some(t), Some(b)) = (top.first().copied(), base.first().copied())
    {
        top = vec![[t[0] - cw * 0.3, t[1]], [t[0] + cw * 0.3, t[1]]];
        base = vec![[b[0] - cw * 0.3, b[1]], [b[0] + cw * 0.3, b[1]]];
    }
    if let Some((lo, hi)) = clip_y {
        clip_area_run(&mut top, &mut base, lo, hi);
    }
    let mut outline = top.clone();
    outline.extend(base.iter().rev().copied());
    // The picture fills the strip's own box and is masked by its outline, so a curve or a
    // sloping baseline never spills outside the area.
    if let Some(picture) = picture
        && let Some(rect) = fill::polygon_rect(&outline)
        && let Some(prims) = ctx.picture_prims(rect, picture, Some(&outline))
    {
        let shape = effects::Shape::Polygon(&outline);
        let fx = fx.filter(|e| !e.is_default());
        if let Some(fx) = fx {
            ctx.out.extend(effects::backdrop(&shape, color, fx));
        }
        ctx.out.extend(prims);
        if let Some(stroke) = stroke {
            ctx.out.push(Prim::Polygon { pts: outline.clone(), fill: [0, 0, 0, 0], stroke: Some(stroke) });
        }
        if let Some(fx) = fx {
            ctx.out.extend(effects::overlay(&shape, color, fx));
        }
        return;
    }
    let Some(p) = pattern.filter(|p| pattern::renderable(p)) else {
        draw_area_run(ctx, top, base, AreaStyle { cw, color, fill, stroke, gradient, fx });
        return;
    };
    let fill = pattern::mid_color(p).unwrap_or(fill);
    let shape = effects::Shape::Polygon(&outline);
    let fx = fx.filter(|e| !e.is_default());
    if let Some(fx) = fx {
        ctx.out.extend(effects::backdrop(&shape, color, fx));
    }
    if let Some(prims) = pattern::area_prims(&top, &base, p) {
        let from = ctx.out.len();
        ctx.out.extend(prims);
        ctx.pattern_ranges.push((from, ctx.out.len()));
        if let Some(stroke) = stroke {
            ctx.out.push(Prim::Polygon { pts: outline.clone(), fill: [0, 0, 0, 0], stroke: Some(stroke) });
        }
    } else if outline.len() >= 3 {
        ctx.out.push(Prim::Polygon { pts: outline.clone(), fill, stroke });
    }
    if let Some(fx) = fx {
        ctx.out.extend(effects::overlay(&shape, color, fx));
    }
}

/// Draws one area series, breaking the fill where a logarithmic axis has no positive stack total.
#[allow(clippy::too_many_arguments)]
fn draw_area_series<'a>(
    ctx: &mut Ctx,
    chart: &'a Chart,
    data: &ChartData,
    series_index: usize,
    s: &SeriesData,
    row: &[Option<(f64, f64)>],
    sc: &Scale,
    g: &SeriesGeom,
    area_labels: &mut Vec<(f32, f32, PointLabel<'a>, VAlign, Rgba)>,
    style: Option<&gridcraft_model::ChartSeriesFormat>,
) {
    let picture = style.and_then(|f| f.picture.as_ref());
    let gradient = style.and_then(|f| f.gradient.as_ref());
    let pattern = style.and_then(|f| f.pattern.as_ref()).filter(|p| pattern::renderable(p));
    let fx = style.map(|f| &f.effects);
    let (fill, stroke) = points::fill(chart, series_index, None, s.color, None);
    // Colour-derived effects (reflection, automatic glow) follow the painted area fill, not the
    // series source colour: a gradient uses its midpoint, a pattern its mid colour, else the fill.
    let effect_fill = match gradient.filter(|g| fill::renderable(g)) {
        Some(g) => fill::mid_color(g),
        None => pattern.and_then(pattern::mid_color).unwrap_or(fill),
    };
    let protect_from = ctx.out.len();
    let mut top = Vec::with_capacity(row.len() * 2);
    let mut base = Vec::with_capacity(row.len());
    for (j, sp) in row.iter().enumerate() {
        let (b, t) = sp.unwrap_or((0.0, 0.0));
        if sc.logarithmic && !(t.is_finite() && t > 0.0) {
            draw_area_run_pattern(
                ctx,
                std::mem::take(&mut top),
                std::mem::take(&mut base),
                (!g.horizontal).then_some((g.plot.y, g.plot.bottom())),
                g.cw,
                effect_fill,
                fill,
                stroke,
                picture,
                pattern,
                gradient,
                fx,
            );
            continue;
        }
        let c = cat_center(g, j);
        let ty = if g.horizontal { val_pos(t, sc, g) } else { val_pos_raw(t, sc, g) };
        top.push([c, ty]);
        let baseline = if sc.logarithmic && b <= 0.0 { sc.min } else { b };
        let by = if g.horizontal { val_pos(baseline, sc, g) } else { val_pos_raw(baseline, sc, g) };
        base.push([c, by]);
        // Source values (not stack totals), just above the top edge like the line labels.
        if g.labels_on
            && sp.is_some()
            && let Some(v) = s.values.get(j).copied().flatten()
            && let Some(label) = point_label(chart, series_index, j, v, (s.source_number_format(j), &s.name, Some(&cat_label(data, j)), None))
        {
            let (lty, lby) = (val_pos(t, sc, g), val_pos(baseline, sc, g));
            let (y, valign) = match label.position {
                Some("center") => ((lty + lby) / 2.0, VAlign::Middle),
                Some("insideEnd") => (lty + (lby - lty) * 0.15, VAlign::Middle),
                Some("insideBase") => (lby + (lty - lby) * 0.15, VAlign::Middle),
                Some("below") => (lby + 5.0, VAlign::Top),
                _ => (lty - 5.0, VAlign::Bottom),
            };
            area_labels.push((c, y, label, valign, effect_fill));
        }
    }
    draw_area_run_pattern(
        ctx,
        top,
        base,
        (!g.horizontal).then_some((g.plot.y, g.plot.bottom())),
        g.cw,
        effect_fill,
        fill,
        stroke,
        picture,
        pattern,
        gradient,
        fx,
    );
    // The series style pass must not recolour any flushed run's shadow, overlay or fill.
    ctx.pattern_ranges.push((protect_from, ctx.out.len()));
}

/// Per-point overrides a bar series takes from its format.
#[derive(Clone, Copy)]
struct BarOpts {
    series: usize,
    slot: f32,
    stacked: bool,
}

/// Draws one column/bar series: a rectangle per category (merged hairlines per pixel column),
/// with data labels placed inside or beside the bar. Point formats override the fill and border
/// of their own bar; such a series is never merged per pixel column, since the bars differ.
#[allow(clippy::too_many_arguments)]
fn draw_bar_series(
    ctx: &mut Ctx,
    chart: &Chart,
    data: &ChartData,
    s: &SeriesData,
    row: &[Option<(f64, f64)>],
    sc: &Scale,
    g: &SeriesGeom,
    opts: BarOpts,
) {
    let base_stroke = (g.style == 9).then_some((WHITE, 1.0));
    let per_point = points::has_overrides(chart, opts.series);
    // Hairline bars are merged per pixel column (their envelope is what shows).
    let cull = merge_hairlines(g.bw, g.labels_on) && !per_point;
    let (series_fill, series_stroke) = points::fill(chart, opts.series, None, s.color, base_stroke);
    let series_pattern = chart.format.series.get(&opts.series).and_then(|f| f.pattern.as_ref()).filter(|p| pattern::renderable(p));
    let series_gradient = chart.format.series.get(&opts.series).and_then(|f| f.gradient.as_ref()).filter(|g| fill::renderable(g));
    let series_picture = chart.format.series.get(&opts.series).and_then(|f| f.picture.as_ref());
    // Merged hairline runs cannot show a pattern or ramp, so they keep its background colour.
    let solid = match series_pattern {
        Some(p) => pattern::mid_color(p).unwrap_or(series_fill),
        None => series_gradient.map_or(series_fill, fill::mid_color),
    };
    let mut sink = BarSink::new(g.bw, g.horizontal, solid, series_stroke, g.nslots, opts.slot, g.group_width, g.separation);
    let mut band_budget = MAX_GRADIENT_BAR_BANDS;
    let mut label_fill = solid;
    for (j, sp) in row.iter().enumerate() {
        let Some((b, t)) = sp else { continue };
        let (fill, stroke) = if per_point { points::fill(chart, opts.series, Some(j), s.color, base_stroke) } else { (series_fill, series_stroke) };
        let point = per_point.then(|| points::point(chart, opts.series, j)).flatten();
        // Point pattern > point gradient > point solid fill > series pattern/gradient > series
        // solid > default.
        let point_pattern = point.and_then(|p| p.pattern.as_ref()).filter(|p| pattern::renderable(p));
        let point_gradient = point.and_then(|p| p.gradient.as_ref()).filter(|g| fill::renderable(g));
        let point_fill = point.is_some_and(|p| p.fill_color.is_some());
        let baseline = if sc.logarithmic && *b <= 0.0 { sc.min } else { *b };
        let (pb, pt) = (val_pos(baseline, sc, g), val_pos(*t, sc, g));
        let c = cat_center(g, j);
        let lo = pb.min(pt);
        let len = (pb - pt).abs();
        if cull {
            sink.bar(ctx, true, c, lo, len);
        } else {
            // A point pattern beats its own gradient and solid fill and the series format; a
            // point gradient beats its own solid fill; a point solid fill beats the series
            // pattern. Within the series format, picture beats pattern, which beats gradient.
            // The budget degrades remaining bars to the background colour.
            let (picture, bar_pattern, gradient, fill) = if let Some(p) = point_pattern {
                (None, Some(p), None, pattern::mid_color(p).unwrap_or(fill))
            } else if let Some(g) = point_gradient {
                (None, None, band(g, &mut band_budget), fill::mid_color(g))
            } else if point_fill {
                (None, None, None, fill)
            } else if let Some(p) = series_picture {
                (Some(p), None, None, solid)
            } else if let Some(p) = series_pattern {
                (None, Some(p), None, pattern::mid_color(p).unwrap_or(solid))
            } else if let Some(g) = series_gradient {
                (None, None, band(g, &mut band_budget), solid)
            } else {
                (None, None, None, fill)
            };
            label_fill = fill;
            let rect = if g.horizontal {
                let y = c + g.group_width / 2.0 - g.bw - opts.slot * g.separation * g.bw;
                Bx { x: lo, y, w: len, h: g.bw }
            } else {
                let x = c - g.group_width / 2.0 + opts.slot * g.separation * g.bw;
                Bx { x, y: lo, w: g.bw, h: len }
            };
            // Series effects with an outer shadow/glow/reflection sit behind the bar; inner
            // shadow and soft edge are alpha overlays painted after the fill. Hairline bars
            // merged per pixel column skip every effect: sub-pixel widths would turn a shadow
            // into noise.
            let fx = chart.format.series.get(&opts.series).map(|f| &f.effects);
            let shape = effects::Shape::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h };
            if let Some(fx) = fx {
                ctx.out.extend(effects::backdrop(&shape, fill, fx));
            }
            let feathered = match fx {
                Some(fx) => ctx.fill_rect_with_effects(rect, picture, bar_pattern, gradient, Some(fill), edge(stroke, rect.w, rect.h), &shape, fx),
                None => {
                    ctx.fill_rect(rect, picture, bar_pattern, gradient, Some(fill), edge(stroke, rect.w, rect.h));
                    false
                }
            };
            if let Some(fx) = fx {
                ctx.out.extend(if feathered { effects::overlay_feathered(&shape, fx) } else { effects::overlay(&shape, fill, fx) });
            }
        }
        if !g.labels_on {
            continue;
        }
        let Some(v) = s.values.get(j).copied().flatten() else { continue };
        let Some(label) = point_label(chart, opts.series, j, v, (s.source_number_format(j), &s.name, Some(&cat_label(data, j)), None)) else {
            continue;
        };
        let mid = (pb + pt) / 2.0;
        let inside = (HAlign::Center, VAlign::Middle);
        if g.horizontal {
            let y = c + g.group_width / 2.0 - g.bw / 2.0 - opts.slot * g.separation * g.bw;
            let (x, color, align, valign) = match label.position {
                Some("center") => (mid, on(label_fill), inside.0, inside.1),
                Some("insideEnd") => (pt + (pb - pt) * 0.15, on(label_fill), inside.0, inside.1),
                Some("insideBase") => (pb + (pt - pb) * 0.15, on(label_fill), inside.0, inside.1),
                Some("left") => (lo - 3.0, TEXT, HAlign::Right, VAlign::Middle),
                Some("right") => (lo + len + 3.0, TEXT, HAlign::Left, VAlign::Middle),
                _ if opts.stacked => (mid, on(label_fill), inside.0, inside.1),
                // A reversed value axis puts `pt` on the left of `pb`; anchor to the value end.
                _ if pt > pb => (pt + 3.0, TEXT, HAlign::Left, VAlign::Middle),
                _ => (pt - 3.0, TEXT, HAlign::Right, VAlign::Middle),
            };
            ctx.data_label_point(x, y, &label, LABEL_SIZE, color, align, valign, label_fill);
        } else {
            let x = c - g.group_width / 2.0 + g.bw / 2.0 + opts.slot * g.separation * g.bw;
            let (y, color, align, valign) = match label.position {
                Some("center") => (mid, on(label_fill), inside.0, inside.1),
                Some("insideEnd") => (pt + (pb - pt) * 0.15, on(label_fill), inside.0, inside.1),
                Some("insideBase") => (pb + (pt - pb) * 0.15, on(label_fill), inside.0, inside.1),
                Some("left") => (mid, TEXT, HAlign::Right, VAlign::Middle),
                Some("right") => (mid, TEXT, HAlign::Left, VAlign::Middle),
                _ if opts.stacked => (mid, on(label_fill), inside.0, inside.1),
                // Screen-space direction from the baseline to the value end, not the value's sign.
                _ if pt < pb => (pt - 2.0, TEXT, HAlign::Center, VAlign::Bottom),
                _ => (pt + 2.0, TEXT, HAlign::Center, VAlign::Top),
            };
            let x = match label.position {
                Some("left") => x - g.bw / 2.0 - 2.0,
                Some("right") => x + g.bw / 2.0 + 2.0,
                _ => x,
            };
            ctx.data_label_point(x, y, &label, LABEL_SIZE, color, align, valign, label_fill);
        }
    }
    sink.finish(ctx);
}

/// Per-series overrides a line takes from its format: stroke width, smoothing and markers.
#[derive(Clone, Copy)]
struct LineOpts {
    series: usize,
    width: f32,
    smooth: bool,
    markers: bool,
}

/// Draws one line series: clipped, log-filtered runs, then point markers and data labels. The
/// series formatting is applied here so per-point markers and segment colours can be drawn over
/// it, and the data labels stay on top.
#[allow(clippy::too_many_arguments)]
fn draw_line_series(
    ctx: &mut Ctx,
    chart: &Chart,
    data: &ChartData,
    s: &SeriesData,
    row: &[Option<(f64, f64)>],
    sc: &Scale,
    g: &SeriesGeom,
    opts: LineOpts,
) {
    // The plotted pixels keep their `f32` coordinates for markers and labels; the clipped line
    // runs use the raw fractions in `f64`, so an extreme value on a tiny manual span still
    // clips to its visible segment instead of overflowing to a non-finite pixel.
    let mut pts: Vec<Option<[f32; 2]>> = Vec::with_capacity(row.len());
    let mut units: Vec<Option<(f64, f64)>> = Vec::with_capacity(row.len());
    for (j, sp) in row.iter().enumerate() {
        let f = sp.filter(|(_, t)| !sc.logarithmic || *t > 0.0).map(|(_, t)| sc.frac_raw(t));
        let cat = cat_center(g, j);
        pts.push(f.map(|f| if g.horizontal { [g.plot.x + f as f32 * g.plot.w, cat] } else { [cat, g.plot.bottom() - f as f32 * g.plot.h] }));
        units.push(f.map(|f| {
            if g.horizontal {
                (f, f64::from(cat - g.plot.y) / f64::from(g.plot.h))
            } else {
                (f64::from(cat - g.plot.x) / f64::from(g.plot.w), 1.0 - f)
            }
        }));
    }
    let start = ctx.out.len();
    draw_clipped_runs(ctx, &units, s.color, g.plot, opts.smooth);
    // Clipped runs draw 2.25pt lines; an explicit chart style sets the stroke width.
    for prim in ctx.out.iter_mut().skip(start) {
        if let Prim::Line { color, width, .. } = prim
            && *color == s.color
        {
            *width = opts.width;
        }
    }
    let mut budget = MarkerBudget::new(chart, opts.series, &pts, Some(g.plot));
    let spec = chart.format.series.get(&opts.series);
    // A hidden connecting line leaves markers as the only geometry: keep them even when the
    // per-category slot is too narrow for the default dense-line marker guard.
    let dense_markers = spec.is_some_and(|s| s.no_line);
    if opts.markers && (g.cw >= 3.0 || dense_markers) {
        draw_base_markers(ctx, chart, opts.series, &pts, MarkerStyle { r: 3.5, color: s.color, plot: Some(g.plot) }, &budget);
    }
    style_series(ctx, start, spec, s.color);
    // A smoothed curve has no straight segment to recolour, so its points keep the series line.
    let width = spec.and_then(|s| s.line_width).unwrap_or(opts.width);
    if !opts.smooth && !spec.is_some_and(|s| s.no_line) {
        draw_point_segments(ctx, chart, opts.series, &pts, s.color, width, Some(g.plot), start);
    }
    if g.cw >= 3.0 || dense_markers {
        draw_point_markers(ctx, chart, opts.series, &pts, MarkerStyle { r: 3.5, color: s.color, plot: Some(g.plot) }, &mut budget);
    }
    if g.labels_on {
        for (j, p) in pts.iter().enumerate() {
            if let (Some(p), Some(v)) = (p, s.values.get(j).copied().flatten())
                && inside_plot(*p, g.plot)
                && let Some(label) = point_label(chart, opts.series, j, v, (s.source_number_format(j), &s.name, Some(&cat_label(data, j)), None))
            {
                let (x, y, align, valign) = match label.position {
                    Some("center") => (p[0], p[1], HAlign::Center, VAlign::Middle),
                    Some("below" | "bottom") => (p[0], p[1] + 5.0, HAlign::Center, VAlign::Top),
                    Some("left") => (p[0] - 5.0, p[1], HAlign::Right, VAlign::Middle),
                    Some("right") => (p[0] + 5.0, p[1], HAlign::Left, VAlign::Middle),
                    _ => (p[0], p[1] - 5.0, HAlign::Center, VAlign::Bottom),
                };
                let key = points::line_color(chart, opts.series, j)
                    .or_else(|| spec.and_then(|s| s.line_color))
                    .or_else(|| spec.and_then(|s| s.marker_fill))
                    .unwrap_or(s.color);
                ctx.data_label_point(x, y, &label, LABEL_SIZE, TEXT, align, valign, key);
            }
        }
    }
}

pub(super) fn cartesian(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, horizontal: bool) {
    let ncat = data.categories.len().max(data.series.iter().map(|s| s.values.len()).max().unwrap_or(0)).min(MAX_CATS);
    if ncat == 0 {
        return;
    }
    let kinds: Vec<ChartKind> = data.series.iter().map(|s| if horizontal { chart.kind } else { s.kind }).collect();
    let fams: Vec<Fam> = kinds.iter().map(|k| family(*k)).collect();
    let any_primary = data.series.iter().any(|s| !s.secondary);
    let sec: Vec<bool> = data.series.iter().map(|s| s.secondary && any_primary && !horizontal).collect();

    let spans = series_spans(data, &fams, &sec, ncat);

    let axes = axis_scales(chart, horizontal, data, &fams, &sec, &spans);
    let Some((s1, f1, u1)) = axes.first() else { return };
    let y1 = ValAxis { scale: *s1, fmt: f1, unit: *u1 };
    let y2 = axes.get(1).map(|(s, f, u)| ValAxis { scale: *s, fmt: f, unit: *u });
    // A forward forecast on a category axis adds empty category slots after the data.
    let fwd = data
        .series
        .iter()
        .enumerate()
        .filter(|(i, _)| kinds.get(*i).is_some_and(|k| supports_trendline(*k)))
        .map(|(_, s)| max_forward(s))
        .fold(0.0, f64::max);
    let ncat_slots = ncat.saturating_add(fwd.min(max_forward_slots(ncat)).ceil() as usize).min(MAX_CATS.max(ncat));
    let labels: Vec<String> = (0..ncat_slots).map(|j| if j < ncat { cat_label(data, j) } else { String::new() }).collect();
    // Outer levels padded to the slots (forecast slots stay in the last group).
    let outer: Vec<Vec<String>> =
        data.category_levels.iter().map(|l| (0..ncat_slots).map(|j| l.get(j).cloned().unwrap_or_default()).collect()).collect();
    let (area, table) = super::table::reserve(ctx, chart, data, area, ncat_slots);
    let category_axis = super::table::category_axis(&table, &labels, &outer);
    let plot = frame(ctx, area, category_axis, &y1, y2.as_ref(), horizontal, chart);
    if !plot.ok() {
        return;
    }
    let scale_of = |i: usize| -> Scale { if sec.get(i).copied().unwrap_or(false) { y2.as_ref().map(|a| a.scale).unwrap_or(*s1) } else { *s1 } };
    let cat_len = if horizontal { plot.h } else { plot.w };
    let cw = cat_len / ncat_slots as f32;

    let (slot_of, nslots) = column_slots(&fams, &sec);
    let gap = chart.format.gap_width.unwrap_or(150.0).clamp(0.0, 500.0) / 100.0;
    let separation = 1.0 - chart.format.overlap.unwrap_or(0.0).clamp(-100.0, 100.0) / 100.0;
    let group = 1.0 + (nslots - 1.0) * separation;
    let bw = cw / (group + gap).max(0.01);
    let group_width = bw * group;
    let labels_on = chart.data_labels && ncat <= MAX_LABELS;
    // Area labels wait until every area is filled, so a later (stacked) area can't paint over them.
    let mut area_labels = Vec::new();
    let geom = SeriesGeom {
        plot,
        horizontal,
        reverse: if horizontal { chart.format.y_axis.reversed } else { chart.format.x_axis.reversed },
        ncat_slots,
        cw,
        bw,
        group_width,
        separation,
        nslots,
        labels_on,
        style: chart.style,
    };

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
            let Some(row) = spans.get(i) else { continue };
            let sc = scale_of(i);
            let style_start = ctx.out.len();
            match pass {
                0 => draw_area_series(ctx, chart, data, i, s, row, &sc, &geom, &mut area_labels, chart.format.series.get(&i)),
                1 => draw_bar_series(
                    ctx,
                    chart,
                    data,
                    s,
                    row,
                    &sc,
                    &geom,
                    BarOpts { series: i, slot: slot_of.get(i).copied().unwrap_or(0) as f32, stacked: fam != Fam::Col },
                ),
                _ => {
                    let kind = kinds.get(i).copied().unwrap_or(ChartKind::Line);
                    let smooth = chart.format.series.get(&i).and_then(|f| f.smooth).unwrap_or(s.smooth);
                    // Point overrides are applied inside the line and bar passes, after their
                    // series formatting; only areas still take the series style here.
                    draw_line_series(
                        ctx,
                        chart,
                        data,
                        s,
                        row,
                        &sc,
                        &geom,
                        LineOpts { series: i, width: line_style_width(chart.style), smooth, markers: has_markers(chart, i, kind) },
                    );
                }
            }
            if pass == 0 {
                style_series(ctx, style_start, chart.format.series.get(&i), s.color);
            }
            ctx.mark_series(style_start, i);
        }
        for (x, y, label, valign, key) in area_labels.drain(..) {
            ctx.data_label_point(x, y, &label, LABEL_SIZE, TEXT, HAlign::Center, valign, key);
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
        let frac = |x: f64, y: f64| {
            let cat = (x - 0.5) / ncat_slots as f64;
            let reversed = if horizontal { chart.format.y_axis.reversed } else { chart.format.x_axis.reversed };
            (if reversed { 1.0 - cat } else { cat }, sc.frac_raw(y))
        };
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
    super::table::draw(ctx, chart, data, plot, table.as_ref(), reversed_categories(chart, horizontal));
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
    let Some((mut xlo, mut xhi)) = value_range(all.iter().flatten().flatten().map(|p| p.0)) else { return };
    // Forecasts extend the x axis to the trendline's ends.
    for (s, pts) in data.series.iter().zip(&all) {
        if let Some((lo, hi)) = value_range(pts.iter().flatten().map(|p| p.0)).filter(|_| !s.trendlines.is_empty()) {
            xlo = xlo.min(lo - max_backward(s));
            xhi = xhi.max(hi + max_forward(s));
        }
    }
    let Some((ylo, yhi)) = value_range(all.iter().flatten().flatten().map(|p| p.1)) else { return };
    // A log axis cannot show a non-positive bound. The forecast pass already extended the lower
    // bound (a backward forecast of 99 under a 100…1000 series leaves 1), so keep it whenever it
    // is positive and only fall back to the smallest positive plotted value when it is not.
    let xlo = if chart.format.x_axis.logarithmic {
        let plotted = all.iter().flatten().flatten().map(|p| p.0).filter(|v| *v > 0.0).fold(xhi, f64::min);
        if xlo > 0.0 { xlo.min(plotted) } else { plotted }
    } else {
        xlo
    };
    let ylo = if chart.format.y_axis.logarithmic {
        let plotted = all.iter().flatten().flatten().map(|p| p.1).filter(|v| *v > 0.0).fold(yhi, f64::min);
        if ylo > 0.0 { ylo.min(plotted) } else { plotted }
    } else {
        ylo
    };
    let xs = configured_scale(xlo, xhi, false, &chart.format.x_axis);
    let ys = configured_scale(ylo, yhi, false, &chart.format.y_axis);
    let fx = Fmt::new(chart.format.x_axis.number_format.as_deref().unwrap_or("General"));
    let fy = Fmt::new(
        chart.format.y_axis.number_format.as_deref().unwrap_or_else(|| data.series.first().map(|s| s.number_format.as_str()).unwrap_or("General")),
    );
    let plot = frame(
        ctx,
        area,
        CatAxis::Numeric(xs, &fx, AxisUnit::of(&chart.format.x_axis, &xs)),
        &ValAxis { scale: ys, fmt: &fy, unit: AxisUnit::of(&chart.format.y_axis, &ys) },
        None,
        false,
        chart,
    );
    if !plot.ok() {
        return;
    }
    let map = |(x, y): (f64, f64)| [plot.x + xs.frac_raw(x) as f32 * plot.w, plot.bottom() - ys.frac_raw(y) as f32 * plot.h];
    // Plot fractions in `f64` for the clipped line runs: clipping happens before the `f32`
    // conversion, so a value far outside a tiny manual span keeps its visible segment.
    let units = |(x, y): (f64, f64)| (xs.frac_raw(x), 1.0 - ys.frac_raw(y));
    let bubble = chart.kind == ChartKind::Bubble;
    let rmax = plot.w.min(plot.h) * 0.12;
    for (i, (s, pts)) in data.series.iter().zip(&all).enumerate() {
        let style_start = ctx.out.len();
        let px: Vec<Option<[f32; 2]>> = pts.iter().map(|p| p.map(map).filter(|p| p[0].is_finite() && p[1].is_finite())).collect();
        if bubble {
            let sizes = s.sizes.as_deref().unwrap_or(&[]);
            let smax = sizes.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
            let mut bubbles: Vec<([f32; 2], f64, usize)> = px
                .iter()
                .enumerate()
                .filter_map(|(j, p)| {
                    let sz = if sizes.is_empty() { Some(1.0) } else { sizes.get(j).copied().flatten() };
                    match (p, sz) {
                        (Some(p), Some(sz)) if sz > 0.0 && inside_plot(*p, plot) => Some((*p, sz, j)),
                        _ => None,
                    }
                })
                .take(MAX_MARKERS)
                .collect();
            bubbles.sort_by(|a, b| b.1.total_cmp(&a.1));
            let smax = if sizes.is_empty() { 1.0 } else { smax };
            let base = [s.color[0], s.color[1], s.color[2], 0xC0];
            for (p, sz, j) in bubbles {
                let r = ((sz / smax).sqrt() as f32 * rmax).max(1.0);
                let (fill, stroke) = points::point_fill(chart, i, j, base, Some((WHITE, 0.75)));
                ctx.out.push(Prim::Circle { cx: p[0], cy: p[1], r, fill: Some(fill), stroke });
            }
        } else {
            let spec = chart.format.series.get(&i);
            let smooth = spec.and_then(|s| s.smooth).unwrap_or(s.smooth);
            let lines = chart.kind == ChartKind::ScatterLines
                || s.kind == ChartKind::ScatterLines
                || spec.is_some_and(|s| s.line_width.is_some() && !s.no_line);
            let mut budget = MarkerBudget::new(chart, i, &px, Some(plot));
            if lines {
                let fracs: Vec<Option<(f64, f64)>> = pts.iter().map(|p| p.map(units).filter(|(u, v)| u.is_finite() && v.is_finite())).collect();
                draw_clipped_runs(ctx, &fracs, s.color, plot, smooth);
            }
            if !lines || spec.is_some_and(|s| s.no_line) || px.len() <= 500 {
                draw_base_markers(ctx, chart, i, &px, MarkerStyle { r: 3.5, color: s.color, plot: Some(plot) }, &budget);
            }
            style_series(ctx, style_start, spec, s.color);
            let width = spec.and_then(|s| s.line_width).unwrap_or(2.25);
            if lines && !smooth && !spec.is_some_and(|s| s.no_line) {
                draw_point_segments(ctx, chart, i, &px, s.color, width, Some(plot), style_start);
            }
            draw_point_markers(ctx, chart, i, &px, MarkerStyle { r: 3.5, color: s.color, plot: Some(plot) }, &mut budget);
        }
        if chart.data_labels && pts.len() <= MAX_LABELS {
            let x_format = Fmt::new("General");
            for (j, (p, raw)) in px.iter().zip(pts).enumerate() {
                if let (Some(p), Some((x, y))) = (p, raw)
                    && inside_plot(*p, plot)
                    && let Some(label) = point_label(chart, i, j, *y, (s.source_number_format(j), &s.name, Some(&x_format.format(*x, None)), None))
                {
                    let (dx, dy, align, valign) = match label.position {
                        Some("center") => (p[0], p[1], HAlign::Center, VAlign::Middle),
                        Some("below" | "bottom") => (p[0], p[1] + 6.0, HAlign::Center, VAlign::Top),
                        Some("left") => (p[0] - 6.0, p[1], HAlign::Right, VAlign::Middle),
                        Some("right") => (p[0] + 6.0, p[1], HAlign::Left, VAlign::Middle),
                        _ => (p[0], p[1] - 6.0, HAlign::Center, VAlign::Bottom),
                    };
                    // The label's legend key matches the marker/bubble actually painted.
                    let key = if bubble {
                        let base = [s.color[0], s.color[1], s.color[2], 0xC0];
                        points::point_fill(chart, i, j, base, None).0
                    } else {
                        points::mark(chart, i, j, 3.5, s.color).and_then(|m| m.fill_color()).unwrap_or(s.color)
                    };
                    ctx.data_label_point(dx, dy, &label, LABEL_SIZE, TEXT, align, valign, key);
                }
            }
        }
        ctx.mark_series(style_start, i);
    }
    let mut trend_labels = Vec::new();
    for (s, pts) in data.series.iter().zip(&all) {
        if s.trendlines.is_empty() {
            continue;
        }
        let pts: Vec<(f64, f64)> = pts.iter().flatten().copied().collect();
        let frac = |x: f64, y: f64| (xs.frac_raw(x), ys.frac_raw(y));
        let px = |(fx, fy): (f64, f64)| [plot.x + fx as f32 * plot.w, plot.bottom() - fy as f32 * plot.h];
        draw_trendlines(ctx, s, &pts, &frac, &px, &mut trend_labels, (xs.min, xs.max));
    }
    draw_trend_labels(ctx, plot, &trend_labels);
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
        let spans = series_spans(&data, &fams, &[false; 3], MAX_CATS);
        assert_eq!(spans.iter().map(Vec::len).collect::<Vec<_>>(), [0, MAX_CATS, 0]);
    }

    #[test]
    fn area_values_keep_their_raw_fraction_and_clip_at_the_plot_bounds() {
        let sc = Scale { min: 0.0, max: 50.0, step: 10.0, logarithmic: false, reversed: false };
        let plot = Bx { x: 0.0, y: 10.0, w: 100.0, h: 50.0 };
        let g = SeriesGeom {
            plot,
            horizontal: false,
            reverse: false,
            ncat_slots: 2,
            cw: 50.0,
            bw: 20.0,
            group_width: 20.0,
            separation: 0.0,
            nslots: 1.0,
            labels_on: false,
            style: 0,
        };
        // A value of 100 against manual bounds 0..50 has fraction 2: the bar form clamps it to
        // the plot top, while an area keeps it above the plot for clipping.
        assert!((val_pos(100.0, &sc, &g) - plot.y).abs() < 1e-4, "bars stay clamped to the plot top");
        assert!((val_pos_raw(100.0, &sc, &g) - (plot.y - plot.h)).abs() < 1e-4, "areas keep their raw fraction");

        // Clipping the segment (0,100)->(100,-100) to the band [0,50] inserts the true crossings:
        // y=50 at x=25 and y=0 at x=50, preserving the slope instead of flattening at the edge.
        let mut top = vec![[0.0, 100.0], [100.0, -100.0]];
        let mut base = vec![[0.0, 0.0], [100.0, 0.0]];
        clip_area_run(&mut top, &mut base, 0.0, 50.0);
        let has = |points: &[[f32; 2]], x: f32, y: f32| points.iter().any(|p| (p[0] - x).abs() < 1e-3 && (p[1] - y).abs() < 1e-3);
        assert!(has(&top, 25.0, 50.0), "the top edge crosses ymax halfway between categories: {top:?}");
        assert!(has(&top, 50.0, 0.0), "and ymin at the next category: {top:?}");
        assert!(top.iter().all(|p| (0.0..=50.0).contains(&p[1])), "the clipped run stays in the band: {top:?}");
        assert!(base.iter().all(|p| p[1] == 0.0), "the baseline stays at ymin: {base:?}");
    }
}
