//! Per-point (`c:dPt`) overrides: the fill, border and marker of a single point.
//!
//! Precedence is the point's own format, then its series' [`ChartSeriesFormat`], then the colour
//! the renderer would have used. An empty `points` map leaves the drawing untouched.

use super::{DARK_TEXT, Prim, Rgba, WHITE};
use crate::Chart;
use gridcraft_model::{ChartKind, ChartPointFormat, ChartSeriesFormat};

/// The override for point `j` of series `si`.
pub(super) fn point(chart: &Chart, si: usize, j: usize) -> Option<&ChartPointFormat> {
    u32::try_from(j).ok().and_then(|j| chart.format.series.get(&si).and_then(|s| s.points.get(&j)))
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

/// Fill and border of a point that has no series-level colours (pie and doughnut slices): only
/// the point's own format is consulted, so an empty map keeps the palette colours.
pub(super) fn point_fill(chart: &Chart, si: usize, j: usize, fill: Rgba, stroke: Option<(Rgba, f32)>) -> (Rgba, Option<(Rgba, f32)>) {
    compose(None, point(chart, si, j), fill, stroke)
}

fn compose(spec: Option<&ChartSeriesFormat>, p: Option<&ChartPointFormat>, fill: Rgba, stroke: Option<(Rgba, f32)>) -> (Rgba, Option<(Rgba, f32)>) {
    let fill = p.and_then(|p| p.fill_color).or_else(|| spec.and_then(|s| s.fill_color)).unwrap_or(fill);
    let series_stroke = match spec.and_then(|s| s.border_width) {
        Some(w) => (w > 0.0).then(|| (spec.and_then(|s| s.line_color).unwrap_or(DARK_TEXT), w)),
        None => stroke,
    };
    let stroke = match p {
        Some(p) => {
            let width =
                p.line_width.or(series_stroke.map(|(_, w)| w)).or_else(|| p.line_color.map(|_| spec.and_then(|s| s.border_width).unwrap_or(1.0)));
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

/// Whether point `j` hides its marker (`marker="none"`).
pub(super) fn hides_marker(chart: &Chart, si: usize, j: usize) -> bool {
    point(chart, si, j).and_then(|p| p.marker.as_deref()) == Some("none")
}

/// Whether the series itself draws markers, so a colour-only point override has a marker to tint.
fn inherits_marker(chart: &Chart, si: usize) -> bool {
    matches!(chart.series_kind(si), ChartKind::LineMarkers | ChartKind::LineStacked100Markers | ChartKind::Scatter)
        || chart.format.series.get(&si).is_some_and(|style| style.marker.is_some() || style.marker_size.is_some())
}

/// Whether point `j` replaces its marker with its own shape, size or colour.
pub(super) fn replaces_marker(chart: &Chart, si: usize, j: usize) -> bool {
    point(chart, si, j).is_some_and(|p| {
        p.marker.is_some() || p.marker_size.is_some() || (inherits_marker(chart, si) && (p.fill_color.is_some() || p.line_color.is_some()))
    })
}

/// A drawn marker: shape, radius, fill and outline.
pub(super) struct Mark<'a> {
    symbol: &'a str,
    r: f32,
    fill: Option<Rgba>,
    stroke: Option<(Rgba, f32)>,
    /// Whether a point or series explicitly chose the stroke colour (not the white default).
    stroke_explicit: bool,
}

/// The marker point `j` asks for, `None` when it keeps the series' marker or hides it.
pub(super) fn mark<'a>(chart: &'a Chart, si: usize, j: usize, r: f32, color: Rgba) -> Option<Mark<'a>> {
    let p = point(chart, si, j)?;
    let colour_only = p.fill_color.is_some() || p.line_color.is_some();
    if p.marker.is_none() && p.marker_size.is_none() && !(colour_only && inherits_marker(chart, si)) {
        return None;
    }
    let spec = chart.format.series.get(&si);
    let symbol = p.marker.as_deref().or_else(|| spec.and_then(|s| s.marker.as_deref())).unwrap_or("circle");
    if symbol == "none" {
        return None;
    }
    let r = p.marker_size.or_else(|| spec.and_then(|s| s.marker_size)).map_or(r, |size| (size / 2.0).clamp(0.5, 36.0));
    let fill = if let Some(fill) = p.fill_color {
        Some(fill)
    } else if spec.is_some_and(|s| s.marker_no_fill) {
        None
    } else {
        Some(spec.and_then(|s| s.marker_fill).unwrap_or(color))
    };
    let stroke_explicit = p.line_color.is_some() || spec.and_then(|s| s.marker_border_color).is_some();
    let stroke = match p.line_color {
        Some(c) => {
            // A point that changes only the colour keeps the series marker-border width.
            let width = p.line_width.or_else(|| spec.and_then(|s| s.marker_border_width.or(s.border_width))).unwrap_or(1.0);
            (width > 0.0).then_some((c, width))
        }
        None => {
            let width = spec.and_then(|s| s.marker_border_width.or(s.border_width));
            let color = spec.and_then(|s| s.marker_border_color);
            match (color, width) {
                (Some(c), w) => {
                    let width = w.unwrap_or(1.0);
                    (width > 0.0).then_some((c, width))
                }
                (None, Some(w)) => (w > 0.0).then_some((DARK_TEXT, w)),
                (None, None) if spec.is_some_and(|s| s.marker_no_fill) => Some((DARK_TEXT, 1.0)),
                (None, None) => Some((WHITE, 0.75)),
            }
        }
    };
    Some(Mark { symbol, r, fill, stroke, stroke_explicit })
}

/// The series' own marker, when it asks for one, for charts that draw markers outside the line
/// helper (radar). `None` keeps the plot marker-free.
pub(super) fn base_mark<'a>(chart: &'a Chart, si: usize, r: f32, color: Rgba) -> Option<Mark<'a>> {
    let spec = chart.format.series.get(&si)?;
    if spec.marker.is_none() && spec.marker_size.is_none() {
        return None;
    }
    let symbol = spec.marker.as_deref().unwrap_or("circle");
    if symbol == "none" {
        return None;
    }
    let r = spec.marker_size.map_or(r, |size| (size / 2.0).clamp(0.5, 36.0));
    let fill = match spec.marker_fill {
        Some(c) => Some(c),
        None if spec.marker_no_fill => None,
        None => Some(color),
    };
    let width = spec.marker_border_width.or(spec.border_width);
    let stroke = match (spec.marker_border_color, width) {
        (Some(c), w) => (w.unwrap_or(1.0) > 0.0).then_some((c, w.unwrap_or(1.0))),
        (None, Some(w)) => (w > 0.0).then_some((DARK_TEXT, w)),
        (None, None) if spec.marker_no_fill => Some((DARK_TEXT, 1.0)),
        (None, None) => Some((WHITE, 0.75)),
    };
    Some(Mark { symbol, r, fill, stroke, stroke_explicit: spec.marker_border_color.is_some() })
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
            let color = m.stroke.filter(|_| m.stroke_explicit).map(|(c, _)| c).or(m.fill).or_else(|| m.stroke.map(|(c, _)| c)).unwrap_or(WHITE);
            let width = m.stroke.map_or(1.5, |(_, w)| w);
            ctx.line(vec![[x - r, y - r], [x + r, y + r]], color, width);
            ctx.line(vec![[x - r, y + r], [x + r, y - r]], color, width);
        }
        "plus" | "dash" => {
            let color = m.stroke.filter(|_| m.stroke_explicit).map(|(c, _)| c).or(m.fill).or_else(|| m.stroke.map(|(c, _)| c)).unwrap_or(WHITE);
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
