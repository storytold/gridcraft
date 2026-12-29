//! Per-point (`c:dPt`) overrides: the fill, border and marker of a single point.
//!
//! Precedence is the point's own format, then its series' [`ChartSeriesFormat`], then the colour
//! the renderer would have used. An empty `points` map leaves the drawing untouched.

use super::{DARK_TEXT, Prim, Rgba, WHITE};
use crate::Chart;
use gridcraft_model::{ChartPointFormat, ChartSeriesFormat};

/// The override for point `j` of series `si`.
pub(super) fn point(chart: &Chart, si: usize, j: usize) -> Option<&ChartPointFormat> {
    u16::try_from(j).ok().and_then(|j| chart.format.series.get(&si).and_then(|s| s.points.get(&j)))
}

/// Whether any point of series `si` carries an override.
pub(super) fn has_overrides(chart: &Chart, si: usize) -> bool {
    chart.format.series.get(&si).is_some_and(|s| !s.points.is_empty())
}

/// Fill and border of a bar/slice: the point's override, else the series format, else `fill` and
/// `stroke` as the caller would have drawn them.
pub(super) fn fill(chart: &Chart, si: usize, j: Option<usize>, fill: Rgba, stroke: Option<(Rgba, f32)>) -> (Rgba, Option<(Rgba, f32)>) {
    compose(chart.format.series.get(&si), j.and_then(|j| point(chart, si, j)), fill, stroke)
}

/// Fill and border of a pie/doughnut slice. The Format pane stores an explicit Shape Fill on the
/// series, so it must reach every slice beneath that slice's point override. With no explicit
/// series colour the palette colour passed by the caller is unchanged.
pub(super) fn point_fill(chart: &Chart, si: usize, j: usize, fill: Rgba, stroke: Option<(Rgba, f32)>) -> (Rgba, Option<(Rgba, f32)>) {
    compose(chart.format.series.get(&si), point(chart, si, j), fill, stroke)
}

fn compose(spec: Option<&ChartSeriesFormat>, p: Option<&ChartPointFormat>, fill: Rgba, stroke: Option<(Rgba, f32)>) -> (Rgba, Option<(Rgba, f32)>) {
    let fill = p.and_then(|p| p.fill_color).or_else(|| spec.and_then(|s| s.fill_color)).unwrap_or(fill);
    let series_stroke = match spec.and_then(|s| s.border_width) {
        Some(w) => (w > 0.0).then(|| (spec.and_then(|s| s.line_color).unwrap_or(DARK_TEXT), w)),
        None => stroke.map(|(color, width)| (spec.and_then(|s| s.line_color).unwrap_or(color), width)),
    };
    let stroke = match p {
        Some(p) => {
            let width = p.line_width.or(series_stroke.map(|(_, w)| w)).or_else(|| p.line_color.map(|_| 1.0));
            match width {
                Some(w) if w > 0.0 => {
                    let color = p.line_color.or(series_stroke.map(|(c, _)| c)).or_else(|| spec.and_then(|s| s.line_color)).unwrap_or(DARK_TEXT);
                    Some((color, w))
                }
                _ => None,
            }
        }
        None => series_stroke,
    };
    (fill, stroke)
}

/// The point's line colour, which paints the segment ending at it.
pub(super) fn line_color(chart: &Chart, si: usize, j: usize) -> Option<Rgba> {
    point(chart, si, j).and_then(|p| p.line_color)
}

/// The point's line width, independent of its colour override.
pub(super) fn line_width(chart: &Chart, si: usize, j: usize) -> Option<f32> {
    point(chart, si, j).and_then(|p| p.line_width)
}

/// Whether point `j` hides its marker (`marker="none"`).
pub(super) fn hides_marker(chart: &Chart, si: usize, j: usize) -> bool {
    point(chart, si, j).and_then(|p| p.marker.as_deref()) == Some("none")
}

fn paint_only(p: &gridcraft_model::ChartPointFormat) -> bool {
    p.fill_color.is_some() || p.line_color.is_some() || p.line_width.is_some()
}

fn marker_visible(chart: &Chart, si: usize, p: &gridcraft_model::ChartPointFormat) -> bool {
    if p.marker.is_some() || p.marker_size.is_some() {
        return true;
    }
    super::cartesian::marker_visible(chart, si, chart.series_kind(si))
}

/// Whether point `j` replaces its marker with its own shape or size.
pub(super) fn replaces_marker(chart: &Chart, si: usize, j: usize) -> bool {
    point(chart, si, j).is_some_and(|p| p.marker.is_some() || p.marker_size.is_some() || (paint_only(p) && marker_visible(chart, si, p)))
}

/// Whether point `j`'s override actually draws a marker (rather than replacing it with `none`).
pub(super) fn draws_marker_override(chart: &Chart, si: usize, j: usize) -> bool {
    let Some(p) = point(chart, si, j) else { return false };
    if p.marker.is_none() && p.marker_size.is_none() && !(paint_only(p) && marker_visible(chart, si, p)) {
        return false;
    }
    let symbol = p.marker.as_deref().or_else(|| chart.format.series.get(&si).and_then(|s| s.marker.as_deref())).unwrap_or("circle");
    symbol != "none"
}

/// A drawn marker: shape, radius, fill and outline.
pub(super) struct Mark<'a> {
    symbol: &'a str,
    r: f32,
    fill: Option<Rgba>,
    stroke: Option<(Rgba, f32)>,
}

impl Mark<'_> {
    /// The fill colour the marker is drawn with (`None` for a border-only marker).
    pub(super) fn fill_color(&self) -> Option<Rgba> {
        self.fill
    }
}

/// The marker point `j` asks for, `None` when it keeps the series' marker or hides it.
pub(super) fn mark<'a>(chart: &'a Chart, si: usize, j: usize, r: f32, series_color: Rgba) -> Option<Mark<'a>> {
    let p = point(chart, si, j)?;
    if p.marker.is_none() && p.marker_size.is_none() && !(paint_only(p) && marker_visible(chart, si, p)) {
        return None;
    }
    let spec = chart.format.series.get(&si);
    let symbol = p.marker.as_deref().or_else(|| spec.and_then(|s| s.marker.as_deref())).unwrap_or("circle");
    if symbol == "none" {
        return None;
    }
    let r = p.marker_size.or_else(|| spec.and_then(|s| s.marker_size)).map_or(r, |size| (size / 2.0).clamp(0.5, 36.0));
    // An explicit point fill wins; otherwise series No Fill hides the stored series colour even
    // for a point that only overrides shape/size.
    let fill = match p.fill_color {
        Some(c) => Some(c),
        None if spec.is_some_and(|s| s.marker_no_fill) => None,
        None => Some(spec.and_then(|s| s.marker_fill).unwrap_or(series_color)),
    };
    let inherited_width = spec.and_then(|s| s.marker_border_width.or(s.border_width)).unwrap_or(1.0);
    let stroke = match p.line_color {
        Some(c) => Some((c, p.line_width.unwrap_or(inherited_width))),
        None if p.line_width.is_some() => {
            // Width-only overrides keep the marker border colour the base marker draws.
            let has_border_width = spec.and_then(|s| s.marker_border_width.or(s.border_width)).is_some();
            let color = spec
                .and_then(|s| s.marker_border_color.or(s.line_color))
                .unwrap_or_else(|| if spec.is_some_and(|s| s.marker_no_fill) || has_border_width { DARK_TEXT } else { WHITE });
            Some((color, p.line_width.unwrap_or(1.0)))
        }
        None => {
            let width = spec.and_then(|s| s.marker_border_width.or(s.border_width));
            let color = spec.and_then(|s| s.marker_border_color);
            match (color, width) {
                (Some(c), w) => Some((c, w.unwrap_or(1.0))),
                (None, Some(w)) => Some((DARK_TEXT, w)),
                (None, None) if spec.is_some_and(|s| s.marker_no_fill) => Some((DARK_TEXT, 1.0)),
                (None, None) if matches!(symbol, "cross" | "plus" | "dash") => Some((
                    spec.map_or(series_color, |s| s.marker_fill.unwrap_or(series_color)),
                    spec.and_then(|s| s.marker_border_width.or(s.border_width)).unwrap_or(1.5),
                )),
                (None, None) => Some((WHITE, 0.75)),
            }
        }
    };
    Some(Mark { symbol, r, fill, stroke })
}

/// Draws `m` at `p`, using the same shapes as the series-level marker styling.
pub(super) fn draw_mark(ctx: &mut super::Ctx, p: [f32; 2], m: &Mark) {
    let [x, y] = p;
    let r = m.r;
    let poly = |pts: Vec<[f32; 2]>| Prim::Polygon { pts, fill: m.fill.unwrap_or([0, 0, 0, 0]), stroke: m.stroke };
    match m.symbol {
        "square" => ctx.out.push(poly(vec![[x - r, y - r], [x + r, y - r], [x + r, y + r], [x - r, y + r]])),
        "diamond" => ctx.out.push(poly(vec![[x, y - r], [x + r, y], [x, y + r], [x - r, y]])),
        "triangle" => ctx.out.push(poly(vec![[x, y - r], [x + r, y + r], [x - r, y + r]])),
        "cross" => {
            let color = m.stroke.map(|(c, _)| c).or(m.fill).unwrap_or(WHITE);
            let width = m.stroke.map_or(1.5, |(_, w)| w);
            ctx.line(vec![[x - r, y - r], [x + r, y + r]], color, width);
            ctx.line(vec![[x - r, y + r], [x + r, y - r]], color, width);
        }
        "plus" | "dash" => {
            let color = m.stroke.map(|(c, _)| c).or(m.fill).unwrap_or(WHITE);
            let width = m.stroke.map_or(1.5, |(_, w)| w);
            ctx.line(vec![[x - r, y], [x + r, y]], color, width);
            if m.symbol == "plus" {
                ctx.line(vec![[x, y - r], [x, y + r]], color, width);
            }
        }
        "star" => {
            let pts: Vec<[f32; 2]> = (0..10)
                .map(|i| {
                    let a = -std::f32::consts::PI / 2.0 + i as f32 * std::f32::consts::PI / 5.0;
                    let radius = if i % 2 == 0 { r } else { r * 0.4 };
                    [x + radius * a.cos(), y + radius * a.sin()]
                })
                .collect();
            for i in 0..pts.len() {
                ctx.out.push(Prim::Polygon {
                    pts: vec![[x, y], pts[i], pts[(i + 1) % pts.len()]],
                    fill: m.fill.unwrap_or([0, 0, 0, 0]),
                    stroke: None,
                });
            }
            if let Some((color, width)) = m.stroke {
                let mut closed = pts;
                if let Some(first) = closed.first().copied() {
                    closed.push(first);
                }
                ctx.line(closed, color, width);
            }
        }
        _ => ctx.out.push(Prim::Circle { cx: x, cy: y, r, fill: m.fill, stroke: m.stroke }),
    }
}
