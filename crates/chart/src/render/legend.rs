use std::borrow::Cow;

use super::frame::Bx;
use super::trend::supports_trendline;
use super::{
    Chart, ChartData, ChartKind, Ctx, DOWN, HAlign, LABEL_SIZE, Look, MAX_SERIES, MAX_TRENDLINES, Prim, Rgba, TEXT, Theme, UP, VAlign, auto_name,
    points_per_series, series_color,
};
use gridcraft_model::LegendPos;

/// How a legend entry's swatch is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swatch {
    Box,
    Line,
    LineMarker,
    Marker,
}

/// Colour of point `j` for charts that colour by point (pie, doughnut, treemap, sunburst).
pub(super) fn point_color(data: &ChartData, j: usize) -> Rgba {
    match (j, data.series.first()) {
        (0, Some(s)) => s.color,
        _ => j.checked_rem(data.palette.len()).and_then(|k| data.palette.get(k)).copied().unwrap_or_else(|| series_color(&Theme::default(), j)),
    }
}

fn first_len(data: &ChartData) -> usize {
    data.series.first().map(|s| s.values.len()).unwrap_or(0)
}

/// Label of category `j`: its name, or its number (1-based) when the chart has no name for that index,
/// whether it has no names at all or fewer names than values.
pub(super) fn cat_label(data: &ChartData, j: usize) -> Cow<'_, str> {
    data.categories.get(j).map_or_else(|| Cow::Owned((j + 1).to_string()), |c| Cow::Borrowed(c.as_str()))
}

/// The cumulative line's colour: the second palette colour, so it stands apart from the bars.
pub(super) fn pareto_line_color(data: &ChartData) -> Rgba {
    data.palette.get(1).copied().or_else(|| data.series.first().map(|_| series_color(&Theme::default(), 1))).unwrap_or(TEXT)
}

/// Interface strings a chart legend can need. The UI passes translated text; the default is
/// English for callers without an interface language (PDF export, tests).
#[derive(Clone, Copy, Debug)]
pub struct ChartLabels<'a> {
    /// Legend name of a Pareto chart's cumulative line.
    pub cumulative: &'a str,
}

impl Default for ChartLabels<'_> {
    fn default() -> Self {
        Self { cumulative: "Cumulative %" }
    }
}

/// Legend entries (text, colour, swatch) `render` draws for this chart; empty when hidden.
pub fn legend_entries(chart: &Chart, data: &ChartData) -> Vec<(String, Rgba, Swatch)> {
    legend_entries_with(chart, data, &ChartLabels::default())
}

/// [`legend_entries`] with interface strings supplied by the UI.
pub fn legend_entries_with(chart: &Chart, data: &ChartData, labels: &ChartLabels<'_>) -> Vec<(String, Rgba, Swatch)> {
    legend_entries_capped(chart, data, labels, None)
}

/// [`legend_entries_with`] for a caller that draws at most what fits in `area` at text `size` (see [`legend_capacity`]):
/// a pie-family legend lists one entry per point, up to 100,000, so it builds only those that can fit.
/// Other charts list at most one entry per series and trendline.
pub(super) fn legend_entries_capped(
    chart: &Chart,
    data: &ChartData,
    labels: &ChartLabels<'_>,
    area: Option<(Bx, f32)>,
) -> Vec<(String, Rgba, Swatch)> {
    if chart.legend == LegendPos::None {
        return vec![];
    }
    match chart.kind {
        // Pie, doughnut (Excel's default `varyColors=1`, so every ring repeats the category colours
        // and the legend names categories rather than series), treemap and sunburst.
        ChartKind::Pie | ChartKind::Doughnut | ChartKind::Treemap | ChartKind::Sunburst => {
            let n = first_len(data).min(points_per_series(data.series.len()));
            let n = area.map_or(n, |(area, size)| legend_capacity(chart.legend, area, n, size));
            (0..n).map(|j| (cat_label(data, j).into_owned(), point_color(data, j), Swatch::Box)).collect()
        }
        ChartKind::Histogram | ChartKind::Funnel | ChartKind::Stock => vec![],
        ChartKind::Pareto => match data.series.first() {
            Some(s) => vec![(s.name.clone(), s.color, Swatch::Box), (labels.cumulative.to_string(), pareto_line_color(data), Swatch::Line)],
            None => vec![],
        },
        ChartKind::Waterfall => {
            if data.series.is_empty() {
                return vec![];
            }
            let total = data.series.first().map(|s| s.color).unwrap_or(TEXT);
            vec![("Increase".into(), UP, Swatch::Box), ("Decrease".into(), DOWN, Swatch::Box), ("Total".into(), total, Swatch::Box)]
        }
        _ => {
            let series = data.series.iter().take(MAX_SERIES);
            let mut out: Vec<(String, Rgba, Swatch)> = series
                .clone()
                .map(|s| {
                    let sw = match s.kind {
                        ChartKind::Line | ChartKind::LineStacked | ChartKind::LineStacked100 | ChartKind::Radar | ChartKind::ScatterLines => {
                            Swatch::Line
                        }
                        ChartKind::LineMarkers | ChartKind::LineStacked100Markers => Swatch::LineMarker,
                        ChartKind::Scatter | ChartKind::Bubble => Swatch::Marker,
                        _ => Swatch::Box,
                    };
                    (s.name.clone(), s.color, sw)
                })
                .collect();
            // Trendlines follow the series, named "Linear (Sales)" unless given a name.
            for s in series.filter(|s| supports_trendline(s.kind)) {
                for t in s.trendlines.iter().take(MAX_TRENDLINES) {
                    out.push((t.spec.name.clone().unwrap_or_else(|| auto_name(t.spec.kind, &s.name)), t.color, Swatch::Line));
                }
            }
            out
        }
    }
}

// ---------------------------------------------------------------- legend

pub(super) fn swatch_w(sw: Swatch, s: f32) -> f32 {
    if sw == Swatch::Box { s } else { s * 2.0 }
}

pub(super) fn draw_swatch(ctx: &mut Ctx, sw: Swatch, x: f32, yc: f32, s: f32, color: Rgba) {
    match sw {
        Swatch::Box => ctx.rect(x, yc - s / 2.0, s, s, color, None),
        Swatch::Line => ctx.hline(x, x + 2.0 * s, yc, color, 2.0),
        Swatch::LineMarker => {
            ctx.hline(x, x + 2.0 * s, yc, color, 2.0);
            ctx.out.push(Prim::Circle { cx: x + s, cy: yc, r: s * 0.35, fill: Some(color), stroke: None });
        }
        Swatch::Marker => ctx.out.push(Prim::Circle { cx: x + s, cy: yc, r: s * 0.4, fill: Some(color), stroke: None }),
    }
}

/// The legend's text as drawn in `area`. A row of the legend takes at most the share of the
/// height its rows may use, so a huge size from the file can't leave the plot no room at all.
pub(super) fn legend_look(ctx: &Ctx, area: Bx) -> Look {
    let look = Look::of(ctx.text.legend, LABEL_SIZE).colored(ctx.colors.legend);
    Look { size: look.size.min((area.h * 0.3 / 1.6).max(LABEL_SIZE)), ..look }
}

/// Legend sizes for text of `size`: label size, row height, swatch size, swatch-to-text gap and
/// gap between entries.
fn legend_metrics(size: f32) -> (f32, f32, f32, f32, f32) {
    (size, size * 1.6, size * 0.8, 4.0, size * 1.3)
}

/// Upper bound on how many of `entries` can be drawn in `area` at text `size`, whatever their text.
pub(super) fn legend_capacity(pos: LegendPos, area: Bx, entries: usize, size: f32) -> usize {
    if entries == 0 || !area.ok() {
        return 0;
    }
    let (_, row_h, s, gap, spacing) = legend_metrics(size);
    match pos {
        LegendPos::None => 0,
        LegendPos::Top | LegendPos::Bottom => {
            let rows = ((area.h * 0.3 / row_h).floor() as usize).max(1);
            // Repeat draw_legend's f32 packing with the narrowest entry (a box and empty label).
            // Stop once all available entries fit, even on very wide charts.
            let mut width = (swatch_w(Swatch::Box, s) + gap).min(area.w);
            let step = spacing + width;
            let needed_per_row = entries.div_ceil(rows);
            let mut per_row = 1;
            while per_row < needed_per_row && width + step <= area.w {
                width += step;
                per_row += 1;
            }
            rows.saturating_mul(per_row).min(entries)
        }
        LegendPos::Left | LegendPos::Right => ((area.h / row_h).floor() as usize).max(1).min(entries),
    }
}

pub(super) fn draw_legend(ctx: &mut Ctx, entries: &[(String, Rgba, Swatch)], pos: LegendPos, area: Bx) -> Bx {
    let look = legend_look(ctx, area);
    let (_, row_h, s, gap, spacing) = legend_metrics(look.size);
    let item_w = |ctx: &Ctx, e: &(String, Rgba, Swatch)| swatch_w(e.2, s) + gap + ctx.look_tw(&e.0, look);
    match pos {
        LegendPos::None => area,
        LegendPos::Top | LegendPos::Bottom => {
            let max_rows = ((area.h * 0.3 / row_h).floor() as usize).max(1);
            let mut rows: Vec<Vec<(usize, f32)>> = vec![vec![]];
            let mut cur = 0.0f32;
            for (i, e) in entries.iter().enumerate() {
                let iw = item_w(ctx, e).min(area.w);
                let need = if cur > 0.0 { spacing + iw } else { iw };
                if cur > 0.0 && cur + need > area.w {
                    if rows.len() >= max_rows {
                        break;
                    }
                    rows.push(vec![]);
                    cur = 0.0;
                }
                cur += if cur > 0.0 { spacing + iw } else { iw };
                if let Some(r) = rows.last_mut() {
                    r.push((i, iw));
                }
            }
            let lh = rows.len() as f32 * row_h;
            let y0 = if pos == LegendPos::Bottom { area.bottom() - lh } else { area.y };
            for (ri, row) in rows.iter().enumerate() {
                let total: f32 = row.iter().map(|(_, w)| w).sum::<f32>() + spacing * row.len().saturating_sub(1) as f32;
                let mut x = area.x + (area.w - total).max(0.0) / 2.0;
                let yc = y0 + ri as f32 * row_h + row_h / 2.0;
                for &(i, iw) in row {
                    if let Some(e) = entries.get(i) {
                        draw_swatch(ctx, e.2, x, yc, s, e.1);
                        let sx = swatch_w(e.2, s) + gap;
                        let t = ctx.look_fit(&e.0, look, (iw - sx).max(0.0) + 0.5);
                        ctx.styled(x + sx, yc, &t, look, TEXT, (HAlign::Left, VAlign::Middle));
                    }
                    x += iw + spacing;
                }
            }
            let used = lh + 4.0;
            if pos == LegendPos::Bottom { Bx { h: area.h - used, ..area } } else { Bx { y: area.y + used, h: area.h - used, ..area } }
        }
        LegendPos::Left | LegendPos::Right => {
            // Widest entry, capped at 35% of the area: once the cap is reached the rest cannot change it.
            let cap = area.w * 0.35;
            let mut colw = 0.0f32;
            for e in entries {
                if colw >= cap {
                    break;
                }
                colw = colw.max(item_w(ctx, e));
            }
            let colw = colw.min(cap);
            let max_rows = ((area.h / row_h).floor() as usize).max(1);
            let n = entries.len().min(max_rows);
            let lh = n as f32 * row_h;
            let y0 = area.y + (area.h - lh).max(0.0) / 2.0;
            let x0 = if pos == LegendPos::Right { area.right() - colw } else { area.x };
            for (i, e) in entries.iter().take(n).enumerate() {
                let yc = y0 + i as f32 * row_h + row_h / 2.0;
                draw_swatch(ctx, e.2, x0, yc, s, e.1);
                let sx = swatch_w(e.2, s) + gap;
                let t = ctx.look_fit(&e.0, look, (colw - sx).max(0.0) + 0.5);
                ctx.styled(x0 + sx, yc, &t, look, TEXT, (HAlign::Left, VAlign::Middle));
            }
            let used = colw + 8.0;
            if pos == LegendPos::Right { Bx { w: area.w - used, ..area } } else { Bx { x: area.x + used, w: area.w - used, ..area } }
        }
    }
}
