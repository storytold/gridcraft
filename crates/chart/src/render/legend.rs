use super::frame::{Bx, on};
use super::lines::style_series;
use super::trend::supports_trendline;
use super::{
    Chart, ChartData, ChartKind, Ctx, DOWN, GRID, HAlign, LABEL_SIZE, MAX_CATS, MAX_SERIES, MAX_TRENDLINES, Prim, Rgba, TEXT, Theme, UP, VAlign,
    WHITE, auto_name, effects, fill, pattern, series_color,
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
            (0..n)
                .map(|j| {
                    let color = super::points::point_fill(chart, 0, j, point_color(data, j), None).0;
                    (cat_label(data, j), color, Swatch::Box)
                })
                .collect()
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
                    let spec = chart.format.series.get(&i);
                    let sw = if matches!(sw, Swatch::Line | Swatch::LineMarker | Swatch::Marker)
                        && spec.is_some_and(|s| s.marker_size.is_some() || s.marker.as_deref().is_some_and(|m| m != "none"))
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

/// The legend's own painted colour, following `Ctx::fill_rect`'s order and renderability checks:
/// a renderable picture paints the image (no colour fill), then a renderable pattern or gradient
/// contributes its midpoint, and anything unrenderable falls through to the stored solid fill.
/// Recolours a bubble series' legend key to match the bubble the plot draws: the source colour
/// at bubble alpha with the outline fields the bubble renderer consumes. Marker overrides do not
/// reach bubbles, so they must not change only the legend key.
fn style_bubble_key(ctx: &mut Ctx, start: usize, spec: Option<&gridcraft_model::ChartSeriesFormat>, color: Rgba) {
    let fill: Rgba = [color[0], color[1], color[2], 0xC0];
    let stroke = if spec.is_some_and(|f| f.no_line) {
        None
    } else {
        let color = spec.and_then(|f| f.line_color).unwrap_or(WHITE);
        let width = spec.and_then(|f| f.line_width).unwrap_or(0.75);
        (width > 0.0).then_some((color, width))
    };
    for prim in &mut ctx.out[start..] {
        if let Prim::Circle { fill: Some(current), stroke: outline, .. } = prim
            && *current == color
        {
            *current = fill;
            *outline = stroke;
        }
    }
}

fn legend_fill(chart: &Chart) -> Option<Rgba> {
    let surface = &chart.format.legend;
    if surface.picture.as_ref().is_some_and(|picture| picture.clone().sanitized().is_some()) {
        return None;
    }
    if let Some(pattern) = surface.pattern.as_ref().filter(|p| pattern::renderable(p)) {
        return pattern::mid_color(pattern);
    }
    if let Some(gradient) = surface.gradient.as_ref().filter(|g| fill::renderable(g)) {
        return Some(fill::mid_color(gradient));
    }
    surface.fill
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
    // automatic glow on an unfilled legend still draws instead of silently vanishing. An unfilled
    // legend has no body to glow through, so the barrier keeps the glow outside its interior.
    let backdrop = fill_color.unwrap_or(TEXT);
    let hollow = fill_color.is_none() && surface.picture.is_none();
    ctx.out.extend(effects::backdrop(&shape, backdrop, &surface.effects, &mut ctx.raster, hollow));
    let stroke = (width > 0.0).then_some((surface.border.unwrap_or(GRID), width));
    // Filter eligibility follows the fill that actually renders: an unsupported gradient or
    // picture falls through to the solid colour just like `legend_fill` and `Ctx::fill_rect`.
    let picture_applies = surface.picture.as_ref().is_some_and(|picture| picture.clone().sanitized().is_some());
    let pattern_applies = surface.pattern.as_ref().is_some_and(pattern::renderable);
    let gradient_applies = surface.gradient.as_ref().is_some_and(fill::renderable);
    let filter_applies = !picture_applies && !pattern_applies && !gradient_applies;
    let mut soft_edge_applied = false;
    let filtered = filter_applies
        // No solid fill: a transparent blur must not paint a panel the legend never asked for.
        .then(|| effects::filtered_fill(&shape, fill_color.unwrap_or([0, 0, 0, 0]), &surface.effects, &mut ctx.raster, &mut soft_edge_applied))
        .flatten();
    let replacement = filter_applies
        .then(|| filtered.is_none().then(|| effects::fallback_fill(&shape, fill_color.unwrap_or([0, 0, 0, 0]), &surface.effects)).flatten())
        .flatten();
    if replacement.is_some() {
        soft_edge_applied = true;
    }
    let fill_filter = if !filter_applies {
        effects::FillFilter::Skipped
    } else if soft_edge_applied {
        effects::FillFilter::Rasterised { soft_edge: true }
    } else if filtered.is_some() {
        effects::FillFilter::Rasterised { soft_edge: false }
    } else {
        effects::FillFilter::Unavailable
    };
    if let Some(prims) = replacement {
        ctx.out.extend(prims);
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some((color, width)), radius: 0.0 });
        }
    } else if let Some(prim) = filtered {
        ctx.out.push(prim);
        if let Some((color, width)) = stroke {
            ctx.out.push(Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: None, stroke: Some((color, width)), radius: 0.0 });
        }
    } else {
        ctx.fill_rect(rect, surface.picture.as_ref(), surface.pattern.as_ref(), surface.gradient.as_ref(), surface.fill, stroke);
    }
    // The backdrop keeps the text-colour fallback so an automatic glow still draws, but the
    // soft-edge bands paint the shape's own fill: without one they stay transparent instead of
    // tinting an unfilled legend.
    ctx.out.extend(effects::overlay(&shape, fill_color.unwrap_or([0, 0, 0, 0]), &surface.effects, &mut ctx.raster, fill_filter));
}

pub(super) fn draw_legend(ctx: &mut Ctx, entries: &[(String, Rgba, Swatch)], pos: LegendPos, area: Bx, chart: &Chart, series_count: usize) -> Bx {
    let size = ctx.font_size("legend", LABEL_SIZE);
    // An explicit role colour still wins inside `text_role`; this is only the automatic default.
    let text_color = legend_fill(chart).filter(|fill| fill[3] == 255).map(on).unwrap_or(TEXT);
    // Category entries do not correspond to series indices.
    let series_count = match chart.kind {
        ChartKind::Pie | ChartKind::Doughnut | ChartKind::Treemap | ChartKind::Sunburst | ChartKind::Waterfall => 0,
        // The cumulative entry is not a source series, so only the first series box takes a format.
        ChartKind::Pareto => series_count.min(1),
        _ => series_count,
    };
    let marker_size = if series_count > 0 { chart.format.series.values().filter_map(|s| s.marker_size).fold(0.0f32, f32::max) } else { 0.0 };
    let row_h = (size * 1.6).max(marker_size + 4.0);
    let s = (size * 0.8).max(marker_size / 2.0);
    let gap = 4.0;
    let spacing = size * 1.3;
    // Entries are drawn through text_role, which applies the legend's weight and capitals:
    // size every slot with the text as it will be rendered.
    let style = ctx.format.text_style("legend");
    let bold = style.bold.unwrap_or(false);
    let drawn = |e: &str| if style.caps.unwrap_or(false) { e.to_uppercase() } else { e.to_string() };
    let item_w = |ctx: &Ctx, e: &(String, Rgba, Swatch)| swatch_w(e.2, s) + gap + ctx.tw_weight_font(&drawn(&e.0), size, bold, style.name.as_deref());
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
                            let spec = chart.format.series.get(&i);
                            if chart.kind == ChartKind::Bubble {
                                style_bubble_key(ctx, start, spec, e.1);
                            } else {
                                style_series(ctx, start, spec, e.1);
                                if matches!(e.2, Swatch::Box)
                                    && let Some(mid) = spec.and_then(|s| {
                                        s.pattern
                                            .as_ref()
                                            .filter(|p| pattern::renderable(p))
                                            .and_then(pattern::mid_color)
                                            .or_else(|| s.gradient.as_ref().filter(|g| fill::renderable(g)).map(fill::mid_color))
                                    })
                                    && let Some(Prim::Rect { fill: Some(fill), .. }) =
                                        ctx.out[start..].iter_mut().find(|p| matches!(p, Prim::Rect { .. }))
                                {
                                    *fill = mid;
                                }
                            }
                        }
                        let sx = swatch_w(e.2, s) + gap;
                        let t = ctx.fit_weight_font(&drawn(&e.0), size, (iw - sx).max(0.0) + 0.5, bold, style.name.as_deref());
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
                    let spec = chart.format.series.get(&i);
                    if chart.kind == ChartKind::Bubble {
                        style_bubble_key(ctx, start, spec, e.1);
                    } else {
                        style_series(ctx, start, spec, e.1);
                    }
                }
                let sx = swatch_w(e.2, s) + gap;
                let t = ctx.fit_weight_font(&drawn(&e.0), size, (colw - sx).max(0.0) + 0.5, bold, style.name.as_deref());
                ctx.text_role("legend", x0 + sx, yc, &t, size, text_color, HAlign::Left, VAlign::Middle);
            }
            let used = colw + 8.0;
            if pos == LegendPos::Right { Bx { w: area.w - used, ..area } } else { Bx { x: area.x + used, w: area.w - used, ..area } }
        }
    }
}
