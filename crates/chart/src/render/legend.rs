use super::frame::{Bx, on};
use super::lines::style_series;
use super::trend::supports_trendline;
use super::{
    Chart, ChartData, ChartKind, Ctx, DOWN, GRID, HAlign, LABEL_SIZE, MAX_CATS, MAX_SERIES, MAX_TRENDLINES, Prim, Rgba, TEXT, Theme, UP, VAlign,
    auto_name, effects, fill, pattern, points, series_color,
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

/// Fill of pie/doughnut category `j`: the same resolution the slice renderer uses, so a point
/// override colours both the slice and its legend key. With no override the palette colour stays.
fn category_key_color(chart: &Chart, data: &ChartData, j: usize) -> Rgba {
    let base = point_color(data, j);
    let (solid, _) = points::point_fill(chart, 0, j, base, None);
    let point = points::point(chart, 0, j);
    let spec = chart.format.series.get(&0);
    // Same precedence as the slice: point pattern > point gradient > point solid, then the
    // series pattern/gradient/solid. A pattern or gradient key uses its midpoint colour.
    if let Some(color) = point.and_then(|p| p.pattern.as_ref()).and_then(pattern::mid_color) {
        return color;
    }
    if let Some(gradient) = point.and_then(|p| p.gradient.as_ref()).filter(|g| fill::renderable(g)) {
        return fill::mid_color(gradient);
    }
    // A point solid fill suppresses the series pattern/gradient exactly as the slice renderer does.
    if point.is_some_and(|p| p.fill_color.is_some()) {
        return solid;
    }
    if let Some(color) = spec.and_then(|s| s.pattern.as_ref()).and_then(pattern::mid_color) {
        return color;
    }
    if let Some(gradient) = spec.and_then(|s| s.gradient.as_ref()).filter(|g| fill::renderable(g)) {
        return fill::mid_color(gradient);
    }
    solid
}

fn first_len(data: &ChartData) -> usize {
    data.series.first().map(|s| s.values.len()).unwrap_or(0)
}

pub(super) fn cat_label(data: &ChartData, j: usize) -> String {
    data.categories.get(j).cloned().unwrap_or_else(|| (j + 1).to_string())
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
    if chart.legend == LegendPos::None {
        return vec![];
    }
    match chart.kind {
        // Pie, doughnut (Excel's default `varyColors=1`, so every ring repeats the category colours
        // and the legend names categories rather than series), treemap and sunburst.
        ChartKind::Pie | ChartKind::Doughnut | ChartKind::Treemap | ChartKind::Sunburst => {
            let n = first_len(data).min(MAX_CATS);
            (0..n).map(|j| (cat_label(data, j), category_key_color(chart, data, j), Swatch::Box)).collect()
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
                .enumerate()
                .map(|(i, s)| {
                    let sw = match s.kind {
                        ChartKind::Line | ChartKind::LineStacked | ChartKind::LineStacked100 | ChartKind::Radar | ChartKind::ScatterLines => {
                            Swatch::Line
                        }
                        ChartKind::LineMarkers | ChartKind::LineStacked100Markers => Swatch::LineMarker,
                        ChartKind::Scatter | ChartKind::Bubble => Swatch::Marker,
                        _ => Swatch::Box,
                    };
                    let sw = if matches!(sw, Swatch::Line | Swatch::LineMarker | Swatch::Marker) && super::cartesian::marker_visible(chart, i, s.kind)
                    {
                        if sw == Swatch::Line { Swatch::LineMarker } else { sw }
                    } else {
                        sw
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

/// The legend's own painted colour: its solid fill, else the pattern or gradient midpoint.
/// `None` when the legend has no colour fill (a picture fill is not one).
fn legend_fill(chart: &Chart) -> Option<Rgba> {
    let surface = &chart.format.legend;
    surface.solid_fill().or_else(|| surface.pattern.as_ref().and_then(pattern::mid_color)).or_else(|| surface.gradient.as_ref().map(fill::mid_color))
}

/// Paints the legend's own fill, gradient, border and effects behind its entries. A default
/// surface draws nothing, keeping the unformatted legend byte-identical.
fn legend_surface(ctx: &mut Ctx, rect: Bx, chart: &Chart) {
    let surface = &chart.format.legend;
    if surface.is_default() {
        return;
    }
    let width = surface.border_width.unwrap_or(if surface.border.is_some() { 1.0 } else { 0.0 });
    let fill_color = legend_fill(chart);
    let shape = effects::Shape::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h };
    // A glow (or shadow) with no explicit colour falls back to the legend's text colour, so an
    // automatic glow on an unfilled legend still draws instead of silently vanishing.
    let backdrop = fill_color.unwrap_or(TEXT);
    ctx.out.extend(effects::backdrop(&shape, backdrop, &surface.effects));
    let stroke = (width > 0.0).then_some((surface.border.unwrap_or(GRID), width));
    let feathered = ctx.fill_rect_with_effects(
        rect,
        surface.picture.as_ref(),
        surface.pattern.as_ref(),
        surface.gradient.as_ref(),
        surface.fill,
        stroke,
        &shape,
        &surface.effects,
    );
    ctx.out.extend(if feathered {
        effects::overlay_feathered(&shape, &surface.effects)
    } else {
        effects::overlay(&shape, backdrop, &surface.effects)
    });
}

pub(super) fn draw_legend(ctx: &mut Ctx, entries: &[(String, Rgba, Swatch)], pos: LegendPos, area: Bx, chart: &Chart, series_count: usize) -> Bx {
    let size = ctx.font_size("legend", LABEL_SIZE);
    // Fit the text the renderer will paint: `text_role` uppercases and bolds from the role style.
    let style = ctx.format.text_style("legend");
    let caps = style.caps.unwrap_or(false);
    let bold = style.bold.unwrap_or(false);
    let display = |s: &str| if caps { s.to_uppercase() } else { s.to_string() };
    // An explicit role colour still wins inside `text_role`; this is only the automatic default.
    let text_color = legend_fill(chart).filter(|fill| fill[3] == 255).map(on).unwrap_or(TEXT);
    // Category entries do not correspond to series indices.
    let series_count = match chart.kind {
        ChartKind::Pie | ChartKind::Doughnut | ChartKind::Treemap | ChartKind::Sunburst | ChartKind::Waterfall => 0,
        _ => series_count,
    };
    let marker_size = if series_count > 0 { chart.format.series.values().filter_map(|s| s.marker_size).fold(0.0f32, f32::max) } else { 0.0 };
    let row_h = (size * 1.6).max(marker_size + 4.0);
    let s = (size * 0.8).max(marker_size / 2.0);
    let gap = 4.0;
    let spacing = size * 1.3;
    let item_w = |ctx: &Ctx, e: &(String, Rgba, Swatch)| swatch_w(e.2, s) + gap + ctx.tw_styled(&display(&e.0), size, bold, &style);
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
            legend_surface(ctx, Bx { x: area.x, y: y0, w: area.w, h: lh }, chart);
            for (ri, row) in rows.iter().enumerate() {
                let total: f32 = row.iter().map(|(_, w)| w).sum::<f32>() + spacing * row.len().saturating_sub(1) as f32;
                let mut x = area.x + (area.w - total).max(0.0) / 2.0;
                let yc = y0 + ri as f32 * row_h + row_h / 2.0;
                for &(i, iw) in row {
                    if let Some(e) = entries.get(i) {
                        let start = ctx.out.len();
                        draw_swatch(ctx, e.2, x, yc, s, e.1);
                        if i < series_count {
                            style_series(ctx, start, chart.format.series.get(&i), e.1);
                        }
                        let sx = swatch_w(e.2, s) + gap;
                        let t = ctx.fit_weight(&display(&e.0), size, (iw - sx).max(0.0) + 0.5, bold);
                        ctx.text_role("legend", x + sx, yc, &t, size, text_color, HAlign::Left, VAlign::Middle);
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
            legend_surface(ctx, Bx { x: x0 - 4.0, y: y0 - 2.0, w: colw + 8.0, h: lh + 4.0 }, chart);
            for (i, e) in entries.iter().take(n).enumerate() {
                let yc = y0 + i as f32 * row_h + row_h / 2.0;
                let start = ctx.out.len();
                draw_swatch(ctx, e.2, x0, yc, s, e.1);
                if i < series_count {
                    style_series(ctx, start, chart.format.series.get(&i), e.1);
                }
                let sx = swatch_w(e.2, s) + gap;
                let t = ctx.fit_weight(&display(&e.0), size, (colw - sx).max(0.0) + 0.5, bold);
                ctx.text_role("legend", x0 + sx, yc, &t, size, text_color, HAlign::Left, VAlign::Middle);
            }
            let used = colw + 8.0;
            if pos == LegendPos::Right { Bx { w: area.w - used, ..area } } else { Bx { x: area.x + used, w: area.w - used, ..area } }
        }
    }
}
