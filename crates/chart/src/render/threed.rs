//! 3-D chart layout: axes/categories stay chart work; the projection, shading and back-to-front
//! geometry come from `craft_drawingml::chart3d::render`, shared with every other chart renderer.

use super::frame::{AxisUnit, Bx, CatAxis, ValAxis, axis_titles, frame};
use super::legend::cat_label;
use super::{
    AXIS, Chart, ChartData, ChartKind, Ctx, Fmt, GRID, HAlign, LABEL_SIZE, MAX_CATS, MAX_SERIES, Prim, Rgba, TEXT, VAlign, WHITE, point_label,
};
use crate::axis::{Scale, clean, fixed_scale, nice_step};
use crate::resolve::MAX_POINTS;
use craft_drawingml::chart3d::render;
use gridcraft_model::{Camera3d, Chart3d, Rotation3d};

pub(super) fn render(ctx: &mut Ctx, chart: &Chart, data: &ChartData, mut area: Bx, td: &Chart3d) {
    area = axis_titles(ctx, chart, area);
    if !area.ok() {
        return;
    }
    use ChartKind::*;
    match chart.kind {
        ColumnClustered | ColumnStacked | ColumnStacked100 | BarClustered | BarStacked | BarStacked100 => bars(ctx, chart, data, area, td),
        Line | LineMarkers | LineStacked | LineStacked100 | LineStacked100Markers => lines(ctx, chart, data, area, td),
        Area | AreaStacked | AreaStacked100 => areas(ctx, chart, data, area, td),
        Pie => pie3d(ctx, chart, data, area, td),
        _ => notice(ctx, area, "3-D view isn't available for this chart type."),
    }
}

fn rect(area: Bx) -> render::Rect {
    render::Rect { x: f64::from(area.x), y: f64::from(area.y), w: f64::from(area.w), h: f64::from(area.h) }
}

fn rotation(r: &Rotation3d) -> craft_drawingml::chart3d::Rotation3D {
    craft_drawingml::chart3d::Rotation3D { x: f64::from(r.x), y: f64::from(r.y), z: f64::from(r.z) }
}

fn camera(c: &Camera3d) -> craft_drawingml::chart3d::Camera3D {
    craft_drawingml::chart3d::Camera3D {
        preset: c.preset.clone(),
        fov: c.fov.map(f64::from),
        zoom: c.zoom.map(f64::from),
        rotation: c.rotation.as_ref().map(rotation),
    }
}

fn view(td: &Chart3d) -> craft_drawingml::chart3d::View3D {
    craft_drawingml::chart3d::View3D {
        rot_x: td.view.rot_x,
        rot_y: td.view.rot_y,
        depth_percent: td.view.depth_percent,
        right_angle_axes: td.view.right_angle_axes,
        perspective: td.view.perspective,
    }
}

fn scene(td: &Chart3d) -> Option<craft_drawingml::chart3d::Scene3D> {
    let scene = td.scene.as_ref()?;
    Some(craft_drawingml::chart3d::Scene3D {
        camera: camera(&scene.camera),
        light: craft_drawingml::chart3d::LightRig {
            rig: scene.light.rig.clone(),
            direction: scene.light.direction.clone(),
            rotation: scene.light.rotation.as_ref().map(rotation),
        },
        backdrop: scene.backdrop.clone(),
    })
}

fn shape(td: &Chart3d) -> Option<craft_drawingml::chart3d::Shape3D> {
    let format = td.format.as_ref()?;
    let bevel = |b: &gridcraft_model::Bevel3d| craft_drawingml::chart3d::Bevel {
        width: f64::from(b.width),
        height: f64::from(b.height),
        preset: b.preset.xml().to_string(),
    };
    Some(craft_drawingml::chart3d::Shape3D {
        bevel_top: format.bevel_top.as_ref().map(bevel),
        bevel_bottom: format.bevel_bottom.as_ref().map(bevel),
        material: format.material.clone(),
        extrusion_height: format.extrusion_height.map(f64::from),
        contour_width: format.contour_width.map(f64::from),
        z: format.z.map(f64::from),
    })
}

fn emit(ctx: &mut Ctx, mesh: render::Mesh) {
    for face in mesh.faces {
        match face {
            render::Face::Polygon { points, fill, stroke, .. } => {
                let pts: Vec<[f32; 2]> = points.iter().map(|p| [p[0] as f32, p[1] as f32]).collect();
                if pts.len() >= 3 {
                    ctx.out.push(Prim::Polygon { pts, fill, stroke: stroke.map(|(c, w)| (c, w as f32)) });
                }
            }
            render::Face::Polyline { points, color, width, .. } => {
                let pts: Vec<[f32; 2]> = points.iter().map(|p| [p[0] as f32, p[1] as f32]).collect();
                ctx.line(pts, color, width as f32);
            }
        }
    }
}

fn labels(data: &ChartData, n: usize) -> Vec<String> {
    (0..n).map(|j| cat_label(data, j)).collect()
}

/// Draws a resolved point label for a 3-D series point, honouring point deletion and the
/// show_* / number-format options the same way the flat renderers do.
#[allow(clippy::too_many_arguments)]
fn draw_label(
    ctx: &mut Ctx,
    chart: &Chart,
    data: &ChartData,
    cats: &[String],
    si: usize,
    j: usize,
    value: f64,
    percentage: Option<f64>,
    default_dy: f64,
    base_anchor: Option<(f64, f64)>,
    center_anchor: Option<(f64, f64)>,
    inside_anchor: Option<(f64, f64)>,
    out: (f64, f64),
    x: f64,
    y: f64,
    key: Rgba,
    max_width: Option<f32>,
) {
    let Some(series) = data.series.get(si) else { return };
    let category = cats.get(j).map(String::as_str);
    let Some(mut label) = point_label(chart, si, j, value, &series.number_format, &series.name, category, percentage) else { return };
    if let Some(width) = max_width.filter(|_| label.position != Some("outsideEnd"))
        && ctx.label_width(&label) > width
    {
        // Keep the label visible: drop the legend-key swatch before giving up on it.
        label.legend_key = false;
        if ctx.label_width(&label) > width {
            return;
        }
    }
    let align_out = if out.0 > 0.0 {
        (HAlign::Left, VAlign::Middle)
    } else if out.0 < 0.0 {
        (HAlign::Right, VAlign::Middle)
    } else if out.1 < 0.0 {
        (HAlign::Center, VAlign::Bottom)
    } else if out.1 > 0.0 {
        (HAlign::Center, VAlign::Top)
    } else {
        (HAlign::Center, VAlign::Middle)
    };
    let (dx, dy, align, valign) = match label.position {
        Some("outsideEnd") => (out.0, out.1, align_out.0, align_out.1),
        Some("insideEnd") => inside_anchor
            .map_or((-out.0 * 0.25, -out.1 * 0.25, HAlign::Center, VAlign::Middle), |(ix, iy)| (ix - x, iy - y, HAlign::Center, VAlign::Middle)),
        Some("insideBase") => {
            base_anchor.map_or((0.0, default_dy, HAlign::Center, VAlign::Middle), |(bx, by)| (bx - x, by - y, HAlign::Center, VAlign::Middle))
        }
        Some("center") => {
            center_anchor.map_or((0.0, 0.0, HAlign::Center, VAlign::Middle), |(cx, cy)| (cx - x, cy - y, HAlign::Center, VAlign::Middle))
        }
        Some("left") | Some("outsideLeft") => (-4.0, 0.0, HAlign::Right, VAlign::Middle),
        Some("right") | Some("outsideRight") => (4.0, 0.0, HAlign::Left, VAlign::Middle),
        _ => center_anchor.map_or((0.0, default_dy, HAlign::Center, VAlign::Middle), |(cx, cy)| (cx - x, cy - y, HAlign::Center, VAlign::Middle)),
    };
    ctx.data_label_point(x as f32 + dx as f32, y as f32 + dy as f32, &label, LABEL_SIZE, TEXT, align, valign, key);
}

/// Attributes the faces emitted in `from..ctx.out.len()` to the series whose colour they carry, so
/// 3-D selection uses ownership instead of the ambiguous colour fallback. A colour shared by two
/// series stays unowned: guessing one would select the wrong series.
fn mark_owners(ctx: &mut Ctx, from: usize, colors: &[Rgba], shading: Option<&render::Shading>) {
    let kinds = [render::FaceKind::Front, render::FaceKind::Top, render::FaceKind::Side];
    let mut found = Vec::new();
    for (i, prim) in ctx.out.iter().enumerate().skip(from) {
        let Some(color) = (match prim {
            Prim::Polygon { fill, .. } => Some(*fill),
            Prim::Line { color, .. } => Some(*color),
            Prim::Circle { fill, .. } => *fill,
            _ => None,
        }) else {
            continue;
        };
        let mut owners = colors
            .iter()
            .enumerate()
            .filter(|(_, base)| **base == color || shading.is_some_and(|shading| kinds.iter().any(|kind| shading.color(**base, *kind) == color)));
        let Some((si, _)) = owners.next() else { continue };
        if owners.next().is_none() {
            found.push((i, si));
        }
    }
    for (i, si) in found {
        ctx.series_ranges.push((i, i + 1, si));
    }
}

/// Attributes faces whose fill is computed by the shared renderer (an area series mixes the
/// shaded colour toward white), matching the exact fill the face carries.
fn mark_fill_owners(ctx: &mut Ctx, from: usize, fills: &[Rgba]) {
    let mut found = Vec::new();
    for (i, prim) in ctx.out.iter().enumerate().skip(from) {
        let Prim::Polygon { fill, .. } = prim else { continue };
        let mut owners = fills.iter().enumerate().filter(|(_, expected)| *expected == fill);
        let Some((si, _)) = owners.next() else { continue };
        if owners.next().is_none() {
            found.push((i, si));
        }
    }
    for (i, si) in found {
        ctx.series_ranges.push((i, i + 1, si));
    }
}

fn is_stacked(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::ColumnStacked
            | ChartKind::ColumnStacked100
            | ChartKind::BarStacked
            | ChartKind::BarStacked100
            | ChartKind::LineStacked
            | ChartKind::LineStacked100
            | ChartKind::LineStacked100Markers
            | ChartKind::AreaStacked
            | ChartKind::AreaStacked100
    )
}

fn is_100(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::ColumnStacked100
            | ChartKind::BarStacked100
            | ChartKind::LineStacked100
            | ChartKind::LineStacked100Markers
            | ChartKind::AreaStacked100
    )
}

/// The ten-interval 3-D value scale: a nice step from the data span, zero-based for columns and
/// bars, with the top rounded up to a whole step. Flat charts keep [`crate::nice_scale`].
fn scale_3d(lo: f64, hi: f64, percent: bool) -> Scale {
    if percent {
        // A negative stack's normalized share can reach -1; keep it on-scale instead of
        // projecting below the plot against a 0..1 tick set. Positive-only stacks stay 0..1.
        let (lo, hi) = (clean(lo).min(0.0), clean(hi).max(1.0));
        return fixed_scale(lo, hi, 0.2);
    }
    let (mut lo, mut hi) = (clean(lo), clean(hi));
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    lo = lo.min(0.0);
    hi = hi.max(0.0);
    if !hi.is_finite() || !lo.is_finite() || hi <= lo {
        return fixed_scale(0.0, 1.0, 0.2);
    }
    let step = nice_step((hi - lo) / 10.0);
    let max = (hi / step - 1e-9).ceil() * step;
    let min = if lo < 0.0 { (lo / step + 1e-9).floor() * step } else { 0.0 };
    if !(max.is_finite() && min.is_finite()) || max <= min {
        return fixed_scale(0.0, 1.0, 0.2);
    }
    Scale { min, max, step, logarithmic: false, reversed: false }
}

/// The 3-D value scale with the value-axis settings applied: the ten-interval 3-D bounds plus
/// explicit minimum/maximum, major unit and reversed direction from `y_axis`.
fn axis_scale(chart: &Chart, lo: f64, hi: f64) -> Scale {
    let mut scale = scale_3d(lo, hi, is_100(chart.kind));
    let axis = &chart.format.y_axis;
    if let Some(min) = axis.minimum.filter(|v| v.is_finite()) {
        scale.min = min;
    }
    if let Some(max) = axis.maximum.filter(|v| v.is_finite()) {
        scale.max = max;
    }
    let mut repaired = false;
    if scale.max <= scale.min {
        // Keep the bound the user asked for: repair the automatic end instead of overwriting it.
        if axis.maximum.is_some() && axis.minimum.is_none() {
            scale.min = scale.max - scale.max.abs().max(1.0);
        } else {
            scale.max = scale.min + scale.min.abs().max(1.0);
        }
        repaired = true;
    }
    // A repaired or extreme explicit bound can leave the automatic step unable to reach both
    // bounds; derive it from the final span so ticks cover the axis.
    let span = scale.max - scale.min;
    if repaired || !(scale.step.is_finite() && scale.step > 0.0) || span / scale.step > 1_000.0 {
        scale.step = nice_step(span / 10.0).max(f64::from_bits(1));
    }
    if let Some(step) = axis.major_unit.filter(|v| v.is_finite() && *v > 0.0) {
        scale.step = step;
    }
    scale.reversed = axis.reversed;
    scale
}

/// The value-axis formatter: a 100%-stacked axis labels shares as percentages.
fn value_format(data: &ChartData, chart: &Chart) -> Fmt {
    if is_100(chart.kind) { Fmt::new("0%") } else { Fmt::new(data.series.first().map_or("General", |s| s.number_format.as_str())) }
}

/// Reserves the receding depth on the sides the back plane moves toward, so the walls and every
/// bar stay inside `area`.
fn recess(area: Bx, offset: [f64; 2]) -> Bx {
    let (dx, dy) = (offset[0] as f32, offset[1] as f32);
    let mut a = area;
    if dx >= 0.0 {
        a.w -= dx;
    } else {
        a.x -= dx;
        a.w += dx;
    }
    if dy < 0.0 {
        a.y -= dy;
        a.h += dy;
    } else {
        a.h -= dy;
    }
    a
}

/// The bounding box of the front plane and the back plane `offset` points away from it.
fn expanded(plot: Bx, offset: [f64; 2]) -> Bx {
    let (dx, dy) = (offset[0] as f32, offset[1] as f32);
    Bx { x: plot.x + dx.min(0.0), y: plot.y + dy.min(0.0), w: plot.w + dx.abs(), h: plot.h + dy.abs() }
}

/// Draws the value and category gridlines on the recessed walls, following the projection so the
/// walls do not look pasted on. Labels stay on the flat front axes.
fn wall_grid(ctx: &mut Ctx, chart: &Chart, projection: &render::Projection, scale: &Scale, n: usize, horizontal: bool) {
    let gy = &chart.format.horizontal_gridline;
    let gx = &chart.format.vertical_gridline;
    let (hy, hyw) = (gy.color.unwrap_or(GRID), gy.width.unwrap_or(0.75));
    let (hx, hxw) = (gx.color.unwrap_or(GRID), gx.width.unwrap_or(0.75));
    // A horizontal bar chart rotates the axes: its value gridlines are vertical on screen.
    let ((gcy, gyw), (gcx, gxw)) = if horizontal { ((hx, hxw), (hy, hyw)) } else { ((hy, hyw), (hx, hxw)) };
    let side = if projection.offset()[0] >= 0.0 { 0.0 } else { 1.0 };
    let p = |u: f64, v: f64, d: f64| {
        let q = projection.project(u, v, d);
        [q[0] as f32, q[1] as f32]
    };
    if chart.gridlines {
        for value in scale.ticks() {
            let f = f64::from(scale.frac(value));
            let (a, b, c, d) = if horizontal {
                (p(f, 0.0, 1.0), p(f, 1.0, 1.0), p(f, 0.0, 0.0), p(f, side, 1.0))
            } else {
                (p(0.0, f, 1.0), p(1.0, f, 1.0), p(side, f, 0.0), p(side, f, 1.0))
            };
            ctx.line(vec![a, b], gcy, gyw);
            ctx.line(vec![c, d], gcy, gyw);
        }
    }
    if chart.format.vertical_gridlines && n > 1 {
        for j in 1..n {
            let f = j as f64 / n as f64;
            let (a, b, c, d) = if horizontal {
                (p(0.0, f, 1.0), p(1.0, f, 1.0), p(side, f, 0.0), p(side, f, 1.0))
            } else {
                (p(f, 0.0, 1.0), p(f, 1.0, 1.0), p(f, 0.0, 0.0), p(f, side, 1.0))
            };
            ctx.line(vec![a, b], gcx, gxw);
            ctx.line(vec![c, d], gcx, gxw);
        }
    }
}

/// Lays out the 3-D plot box: the frame's front-plane axes, the recessed walls and their grid.
fn layout(ctx: &mut Ctx, chart: &Chart, area: Bx, cats: &[String], scale: &Scale, fmt: &Fmt, td: &Chart3d) -> Option<(Bx, render::Projection)> {
    let horizontal = matches!(chart.kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
    // The value axis is the y role for every 3-D kind, horizontal bars included (category = x).
    let unit = AxisUnit::of(&chart.format.y_axis);
    let model_view = view(td);
    let reserve = render::depth_offset(&model_view, f64::from(area.w), f64::from(area.h));
    let plot = frame(ctx, recess(area, reserve), CatAxis::Labels(cats, &[]), &ValAxis { scale: *scale, fmt, unit }, None, horizontal, chart);
    if !plot.ok() {
        return None;
    }
    let projection = render::Projection::new(&model_view, rect(plot));
    let bbox = expanded(plot, projection.offset());
    let style = &chart.format.plot_area;
    let width = style.border_width.unwrap_or(if style.border.is_some() { 1.0 } else { 0.0 });
    // A transparent plot fill shows Excel's default grey 3-D wall; no fill leaves the sheet
    // background. Either way the recessed box gets a solid backdrop, so the walls, grid and bars
    // never sit on a blank strip.
    let solid = style.solid_fill();
    let opaque = matches!(solid, Some(c) if c[3] > 0);
    let wall = match solid {
        Some(c) if c[3] > 0 => c,
        Some(_) => [0x91, 0x91, 0x91, 0xFF],
        None => WHITE,
    };
    if style.picture.is_none() && style.pattern.is_none() && style.gradient.is_none() && !opaque {
        ctx.fill_rect(bbox, None, None, None, Some(wall), None);
    } else {
        ctx.fill_rect(bbox, style.picture.as_ref(), style.pattern.as_ref(), style.gradient.as_ref(), style.fill, None);
    }
    emit(ctx, render::wall_faces(rect(plot), &model_view, wall));
    wall_grid(ctx, chart, &projection, scale, cats.len(), horizontal);
    // The box fill covered the front axes; draw them again on the front plane.
    let ax = chart.format.x_axis.line.color.unwrap_or(AXIS);
    let awx = chart.format.x_axis.line.width.unwrap_or(0.75);
    let ay = chart.format.y_axis.line.color.unwrap_or(AXIS);
    let awy = chart.format.y_axis.line.width.unwrap_or(0.75);
    let zero = if scale.min <= 0.0 && scale.max >= 0.0 { 0.0 } else { scale.min };
    if horizontal {
        // The vertical zero line is the category axis (x role); the bottom value axis is y.
        ctx.vline(plot.x + scale.frac(zero) * plot.w, plot.y, plot.bottom(), ax, awx);
    } else {
        ctx.hline(plot.x, plot.right(), plot.bottom() - scale.frac(zero) * plot.h, ax, awx);
        ctx.vline(plot.x, plot.y, plot.bottom(), ay, awy);
    }
    if width > 0.0 {
        ctx.out.push(Prim::Rect {
            x: bbox.x,
            y: bbox.y,
            w: bbox.w,
            h: bbox.h,
            fill: None,
            stroke: Some((style.border.unwrap_or(GRID), width)),
            radius: 0.0,
        });
    }
    Some((plot, projection))
}

/// Per-series (base, top) values for every category, stacked where the kind stacks.
pub(super) fn spans(data: &ChartData, n: usize, kind: ChartKind) -> (Vec<Vec<(f64, f64)>>, f64, f64) {
    let stacked = is_stacked(kind);
    let pct = is_100(kind);
    let nser = data.series.len().min(MAX_SERIES);
    let mut out: Vec<Vec<(f64, f64)>> = vec![vec![(0.0, 0.0); n]; nser];
    let mut lo = 0.0f64;
    let mut hi = 0.0f64;
    if stacked {
        // Positive and negative stacks accumulate independently. Their totals come from every
        // series, so a percentage series starts where the previous one ended.
        let mut positive = vec![0.0f64; n];
        let mut negative = vec![0.0f64; n];
        let totals: Vec<(f64, f64)> = (0..n)
            .map(|j| {
                let values = data.series.iter().take(nser).filter_map(|s| s.values.get(j).copied().flatten()).map(clean);
                (values.clone().filter(|v| *v > 0.0).sum(), values.filter(|v| *v < 0.0).map(f64::abs).sum())
            })
            .collect();
        for (si, s) in data.series.iter().take(nser).enumerate() {
            for (j, slot) in out[si].iter_mut().enumerate().take(n) {
                let v = clean(s.values.get(j).copied().flatten().unwrap_or(0.0));
                let v = if pct {
                    if v >= 0.0 && totals[j].0 > 0.0 {
                        v / totals[j].0
                    } else if v < 0.0 && totals[j].1 > 0.0 {
                        v / totals[j].1
                    } else {
                        0.0
                    }
                } else {
                    v
                };
                let (base, top) = if v >= 0.0 {
                    let base = positive[j];
                    positive[j] = base + v;
                    (base, positive[j])
                } else {
                    let base = negative[j];
                    negative[j] = base + v;
                    (base, negative[j])
                };
                *slot = (base, top);
                lo = lo.min(base).min(top);
                hi = hi.max(base).max(top);
            }
        }
    } else {
        for (si, s) in data.series.iter().take(nser).enumerate() {
            for (j, slot) in out[si].iter_mut().enumerate().take(n) {
                let v = clean(s.values.get(j).copied().flatten().unwrap_or(0.0));
                *slot = (0.0, v);
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        lo = 0.0f64.min(lo);
        hi = 0.0f64.max(hi);
    }
    (out, lo, hi)
}

/// The normalized (0–1) spans and a projection shared by the faces and data labels.
fn normalized(data: &ChartData, chart: &Chart, n: usize, scale: &crate::axis::Scale) -> Vec<Vec<(f64, f64)>> {
    let (spans, _, _) = spans(data, n, chart.kind);
    spans
        .into_iter()
        .map(|row| row.into_iter().map(|(b, t)| (f64::from(scale.frac(b)).clamp(0.0, 1.0), f64::from(scale.frac(t)).clamp(0.0, 1.0))).collect())
        .collect()
}

fn bars(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let horizontal = matches!(chart.kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
    let (raw_spans, lo, hi) = spans(data, n, chart.kind);
    let scale = axis_scale(chart, lo, hi);
    let fmt = value_format(data, chart);
    let cats = labels(data, n);
    let Some((plot, projection)) = layout(ctx, chart, area, &cats, &scale, &fmt, td) else {
        return;
    };
    let model_view = view(td);
    let model_scene = scene(td);
    let model_shape = shape(td);
    let spans = normalized(data, chart, n, &scale);
    let reversed = chart.format.x_axis.reversed;
    // The labels are reversed by the frame; the shared faces keep source category order, so
    // reverse each series' spans before handing them to the projection.
    let reversed_spans: Vec<Vec<(f64, f64)>>;
    let face_spans = if reversed {
        reversed_spans = spans.iter().map(|row| row.iter().rev().copied().collect()).collect();
        &reversed_spans
    } else {
        &spans
    };
    let colors: Vec<Rgba> = data.series.iter().take(nser).map(|s| s.color).collect();
    // The shared renderer has no pyramid-to-max geometry. Never preview it as a box.
    if td.bar_shape == "pyramidToMax" {
        notice(ctx, area, "pyramidToMax is not available in the preview");
        return;
    }

    let bar_shape = match td.bar_shape.as_str() {
        "cylinder" => render::BarShape::Cylinder,
        "cone" => render::BarShape::Cone,
        "coneToMax" => render::BarShape::ConeToMax,
        "pyramid" => render::BarShape::Pyramid,
        _ => render::BarShape::Box,
    };
    let spec = render::Bars {
        plot: rect(plot),
        view: &model_view,
        shading: render::Shading::new(model_shape.as_ref(), model_scene.as_ref()),
        spans: face_spans,
        colors: &colors,
        horizontal,
        shape: bar_shape,
    };
    // The shared cylinder assumes Excel's vertical bar: its ellipse lives in the category/depth
    // plane and its body runs along the value axis. A horizontal bar's value is the `u` axis, so
    // use the mirrored geometry there rather than stretching the shared cap along the bar.
    let start = ctx.out.len();
    let mesh = if horizontal && bar_shape == render::BarShape::Cylinder { horizontal_cylinder_faces(&spec) } else { render::bar_faces(&spec) };
    emit(ctx, mesh);
    mark_owners(ctx, start, &colors, Some(&spec.shading));
    // Data labels ride on the end face's centre.
    if chart.data_labels && n <= 200 {
        let depth = projection.depth_extent(&model_view);
        let slot = depth / nser as f64;
        let pct = is_100(chart.kind);
        for si in 0..nser {
            let Some(row) = spans.get(si) else { continue };
            for (j, &(base_span, top)) in row.iter().enumerate() {
                let at = if reversed { n - 1 - j } else { j };
                let (u0, u1) = ((at as f64 + 0.16) / n as f64, (at as f64 + 0.84) / n as f64);
                let z0 = 0.08 + slot * si as f64;
                let [x, y] = if horizontal {
                    projection.project(top, (at as f64 + 0.84) / n as f64, z0)
                } else {
                    projection.project((u0 + u1) / 2.0, top, z0)
                };
                let [bx, by] = if horizontal {
                    projection.project(base_span, (at as f64 + 0.84) / n as f64, z0)
                } else {
                    projection.project((u0 + u1) / 2.0, base_span, z0)
                };
                let out = if horizontal { (if top > base_span { 4.0 } else { -4.0 }, 0.0) } else { (0.0, if top < base_span { -4.0 } else { 4.0 }) };
                let Some(base) = data.series.get(si).and_then(|s| s.values.get(j)).copied().flatten() else { continue };
                let (raw_base, raw_top) = raw_spans.get(si).and_then(|row| row.get(j)).copied().unwrap_or((0.0, base));
                let percentage = pct.then_some(raw_top - raw_base);
                let key = data.series.get(si).map_or(TEXT, |s| s.color);
                draw_label(ctx, chart, data, &cats, si, j, base, percentage, -2.0, Some((bx, by)), None, None, out, x, y, key, None);
            }
        }
    }
}

/// Horizontal bars' cylinders: the shared `render::bar_faces` cylinder puts its elliptical caps
/// in the `u`–depth plane and runs its body along `w`, which is Excel's vertical-column layout.
/// For a horizontal bar the value runs along `u`, so the caps belong in the `w`–depth plane at
/// the value endpoint and the body along `u`. The colours, depths and slot geometry match the
/// shared path, so only the axis assignment changes.
fn horizontal_cylinder_faces(spec: &render::Bars<'_>) -> render::Mesh {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    let mut mesh = render::Mesh::default();
    let nser = spec.spans.len().min(spec.colors.len().max(1));
    let n = spec.spans.iter().map(Vec::len).max().unwrap_or(0);
    if n == 0 || nser == 0 {
        return mesh;
    }
    let projection = render::Projection::new(spec.view, spec.plot);
    let depth = projection.depth_extent(spec.view);
    let slot = depth / nser as f64;
    for si in (0..nser).rev() {
        let Some(spans) = spec.spans.get(si) else { continue };
        let color = spec.colors.get(si).copied().unwrap_or([64, 64, 64, 255]);
        let z0 = 0.02 + slot * si as f64;
        let z1 = z0 + slot * 0.8;
        let front = spec.shading.color(color, render::FaceKind::Front);
        let top_fill = spec.shading.color(color, render::FaceKind::Top);
        let side_fill = spec.shading.color(color, render::FaceKind::Side);
        for (j, &(base, top)) in spans.iter().enumerate() {
            let (c0, c1) = ((j as f64 + 0.16) / n as f64, (j as f64 + 0.84) / n as f64);
            // `top` is the value endpoint even when it is below `base` (a negative value or a
            // reversed value axis); the band and body keep ordered coordinates.
            let (u0, u1) = (base.min(top), base.max(top));
            let (w0, w1) = (c0, c1);
            if u1 - u0 <= 0.0 || w1 - w0 <= 0.0 {
                continue;
            }
            let (wc, zc) = ((w0 + w1) / 2.0, (z0 + z1) / 2.0);
            let (rw, rz) = ((w1 - w0) / 2.0, (z1 - z0) / 2.0);
            // An ellipse in the category/depth plane at a constant value coordinate.
            let arc = |from: f64, to: f64, u: f64, steps: usize| -> Vec<render::Point> {
                (0..=steps)
                    .map(|k| {
                        let a = from + (to - from) * k as f64 / steps as f64;
                        projection.project(u, wc + rw * a.cos(), zc + rz * a.sin())
                    })
                    .collect()
            };
            // The cap at the value endpoint, mirrored around the bar's thickness and depth.
            mesh.push(render::Face::Polygon { points: arc(0.0, TAU, top, 24), fill: top_fill, stroke: None, depth: projection.depth(top, wc, z1) });
            // The far sliver of the curved wall, from the top silhouette to the back.
            let mut band = arc(0.0, FRAC_PI_2, u1, 6);
            band.push(projection.project(u0, wc, z1));
            band.append(&mut arc(FRAC_PI_2, 0.0, u0, 6));
            mesh.push(render::Face::Polygon { points: band, fill: side_fill, stroke: None, depth: projection.depth(u0, wc, z1) });
            // The near half of the base rim, up the top silhouette, then the near half of the
            // value-end rim: the body stays a cylinder along the value axis.
            let mut body = arc(-PI, 0.0, u0, 24);
            body.extend(arc(0.0, -PI, u1, 24));
            mesh.push(render::Face::Polygon { points: body, fill: front, stroke: None, depth: projection.depth(u0, wc, zc) });
        }
    }
    mesh.finish()
}

fn lines(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let (_, lo, hi) = spans(data, n, chart.kind);
    let scale = axis_scale(chart, lo, hi);
    let stacked = is_stacked(chart.kind);
    let stacked_spans = stacked.then(|| normalized(data, chart, n, &scale));
    let fmt = value_format(data, chart);
    let cats = labels(data, n);
    let Some((plot, _)) = layout(ctx, chart, area, &cats, &scale, &fmt, td) else { return };
    let model_view = view(td);
    let projection = render::Projection::new(&model_view, rect(plot));
    // A gap starts a new run. Every run keeps its source series' depth: the shared line_faces
    // assigns depth by entry index, so submitting two runs would move the second one to a
    // different series' layer.
    let colors: Vec<Rgba> = data.series.iter().take(nser).map(|s| s.color).collect();
    let start = ctx.out.len();
    let mut marker_points: Vec<([f64; 2], Rgba)> = Vec::new();
    let mut mesh = render::Mesh::default();
    for (si, s) in data.series.iter().take(nser).enumerate() {
        let depth = if nser == 1 { 0.45 } else { 0.1 + 0.8 * si as f64 / (nser - 1) as f64 };
        let face_depth = projection.depth(0.0, 0.0, depth);
        let markers = matches!(chart.kind, ChartKind::LineMarkers | ChartKind::LineStacked100Markers);
        let style = chart.format.series.get(&si);
        let no_line = style.is_some_and(|style| style.no_line);
        let line_width = style.and_then(|style| style.line_width).unwrap_or(2.25) as f64;
        let mut points = Vec::with_capacity(n);
        for j in 0..n {
            let value = s.values.get(j).copied().flatten();
            if value.is_none() {
                if points.len() >= 2 && !no_line {
                    let pts = points.iter().map(|&(u, v)| projection.project(u, v, depth)).collect();
                    mesh.push(render::Face::Polyline { points: pts, color: s.color, width: line_width, depth: face_depth });
                }
                points.clear();
                continue;
            }
            let v = stacked_spans
                .as_ref()
                .and_then(|rows| rows.get(si).and_then(|row| row.get(j)).map(|&(_, top)| top))
                .unwrap_or_else(|| f64::from(scale.frac(clean(value.unwrap_or(0.0)))))
                .clamp(0.0, 1.0);
            let at = if chart.format.x_axis.reversed { n - 1 - j } else { j };
            points.push(((at as f64 + 0.5) / n as f64, v));
            if markers {
                // Marker-enabled lines keep a marker per present point, including an isolated
                // point whose run is too short to emit a line. Emitted after the mesh below so a
                // later series' stroke cannot cover an earlier marker.
                marker_points.push((projection.project((at as f64 + 0.5) / n as f64, v, depth), s.color));
            }
            if points.len() > MAX_POINTS {
                points.remove(0);
            }
        }
        if points.len() >= 2 && !no_line {
            let pts = points.iter().map(|&(u, v)| projection.project(u, v, depth)).collect();
            mesh.push(render::Face::Polyline { points: pts, color: s.color, width: line_width, depth: face_depth });
        }
    }
    emit(ctx, mesh.finish());
    for ([x, y], color) in marker_points {
        ctx.out.push(Prim::Circle { cx: x as f32, cy: y as f32, r: 3.0, fill: Some(color), stroke: None });
    }
    // Attribute the geometry before label backdrops can emit pattern lines of their own.
    mark_owners(ctx, start, &colors, None);
    if chart.data_labels && n <= 200 {
        let pct = is_100(chart.kind);
        let raw = spans(data, n, chart.kind).0;
        for (si, s) in data.series.iter().take(nser).enumerate() {
            let depth = if nser == 1 { 0.45 } else { 0.1 + 0.8 * si as f64 / (nser - 1) as f64 };
            for j in 0..n {
                let Some(value) = s.values.get(j).copied().flatten() else { continue };
                let v = stacked_spans
                    .as_ref()
                    .and_then(|rows| rows.get(si).and_then(|row| row.get(j)).map(|&(_, top)| top))
                    .unwrap_or_else(|| f64::from(scale.frac(clean(value))))
                    .clamp(0.0, 1.0);
                let at = if chart.format.x_axis.reversed { n - 1 - j } else { j };
                let [x, y] = projection.project((at as f64 + 0.5) / n as f64, v, depth);
                let (base, top) = raw.get(si).and_then(|row| row.get(j)).copied().unwrap_or((0.0, value));
                draw_label(
                    ctx,
                    chart,
                    data,
                    &cats,
                    si,
                    j,
                    value,
                    pct.then_some(top - base),
                    -4.0,
                    None,
                    None,
                    None,
                    (0.0, -4.0),
                    x,
                    y,
                    s.color,
                    None,
                );
            }
        }
    }
}

fn areas(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let (_, lo, hi) = spans(data, n, chart.kind);
    let scale = axis_scale(chart, lo, hi);
    let fmt = value_format(data, chart);
    let cats = labels(data, n);
    let Some((plot, _)) = layout(ctx, chart, area, &cats, &scale, &fmt, td) else {
        return;
    };
    let model_view = view(td);
    let model_scene = scene(td);
    let model_shape = shape(td);
    let face_spans = normalized(data, chart, n, &scale);
    let face_spans: Vec<Vec<(f64, f64)>> =
        if chart.format.x_axis.reversed { face_spans.iter().map(|row| row.iter().rev().copied().collect()).collect() } else { face_spans };
    let colors: Vec<Rgba> = data.series.iter().take(nser).map(|s| s.color).collect();
    let shading = render::Shading::new(model_shape.as_ref(), model_scene.as_ref());
    let start = ctx.out.len();
    emit(ctx, render::area_faces(rect(plot), &model_view, &face_spans, &colors, shading));
    let fills: Vec<Rgba> =
        colors.iter().map(|color| render::mix(shading.color(*color, render::FaceKind::Front), [255, 255, 255, 255], 0.05)).collect();
    mark_fill_owners(ctx, start, &fills);
    if chart.data_labels && n <= 200 {
        let pct = is_100(chart.kind);
        let raw = spans(data, n, chart.kind).0;
        let model_view = view(td);
        let projection = render::Projection::new(&model_view, rect(plot));
        for (si, s) in data.series.iter().take(nser).enumerate() {
            let depth = if nser == 1 { 0.45 } else { 0.1 + 0.8 * si as f64 / (nser - 1) as f64 };
            for j in 0..n {
                let Some((_, top)) = face_spans.get(si).and_then(|row| row.get(j)).copied() else { continue };
                // `face_spans` is reversed for display, so position `j` is source index `sj`.
                let sj = if chart.format.x_axis.reversed { n - 1 - j } else { j };
                let Some(value) = s.values.get(sj).copied().flatten() else { continue };
                let [x, y] = projection.project((j as f64 + 0.5) / n as f64, top, depth);
                let (base, top) = raw.get(si).and_then(|row| row.get(sj)).copied().unwrap_or((0.0, value));
                draw_label(
                    ctx,
                    chart,
                    data,
                    &cats,
                    si,
                    sj,
                    value,
                    pct.then_some(top - base),
                    -4.0,
                    None,
                    None,
                    None,
                    (0.0, -4.0),
                    x,
                    y,
                    s.color,
                    None,
                );
            }
        }
    }
}

fn pie3d(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let Some(s) = data.series.first() else { return };
    let n = s.values.len().min(MAX_CATS);
    let values: Vec<f64> = (0..n).map(|j| s.values.get(j).copied().flatten().unwrap_or(0.0).max(0.0)).collect();
    let colors: Vec<Rgba> = (0..n).map(|j| super::legend::point_color(data, j)).collect();
    let cats = labels(data, n);
    let model_view = view(td);
    let start = ctx.out.len();
    emit(ctx, render::pie_faces(rect(area), &model_view, &values, &colors, f64::from(chart.first_slice_angle)));
    // A pie uses only its first series: every slice face belongs to series 0.
    ctx.mark_series(start, 0);
    if chart.data_labels {
        let total: f64 = values.iter().sum();
        let mut a = (chart.first_slice_angle as f32 % 360.0) * std::f32::consts::TAU / 360.0;
        // The shared pie rim is an ellipse: rx = min(0.36w, 1.152h), ry = 0.45rx.
        let rx = (area.w * 0.36).min(area.h * 1.152).max(8.0) * 0.95;
        let ry = rx * 0.45;
        for (j, v) in values.iter().enumerate() {
            let sweep = if total > 0.0 { (*v / total) as f32 * std::f32::consts::TAU } else { 0.0 };
            let mid = a + sweep / 2.0;
            let (x, y) = (area.cx() + rx * mid.sin(), area.cy() - ry * mid.cos());
            a += sweep;
            let Some(raw) = s.values.get(j).copied().flatten() else { continue };
            let percentage = (total > 0.0).then_some(*v / total);
            draw_label(
                ctx,
                chart,
                data,
                &cats,
                0,
                j,
                raw,
                percentage,
                0.0,
                None,
                Some((area.cx() as f64 + rx as f64 * 0.65 * mid.sin() as f64, area.cy() as f64 - ry as f64 * 0.65 * mid.cos() as f64)),
                Some((area.cx() as f64 + rx as f64 * 0.82 * mid.sin() as f64, area.cy() as f64 - ry as f64 * 0.82 * mid.cos() as f64)),
                (6.0 * mid.sin() as f64, -6.0 * mid.cos() as f64),
                x as f64,
                y as f64,
                colors.get(j).copied().unwrap_or(TEXT),
                Some(sweep * rx * 0.65 * 0.9),
            );
        }
    }
}

fn notice(ctx: &mut Ctx, area: Bx, text: &str) {
    let w = (area.w * 0.7).max(40.0);
    let h = 44.0;
    ctx.out.push(Prim::Rect {
        x: area.cx() - w / 2.0,
        y: area.cy() - h / 2.0,
        w,
        h,
        fill: Some([0xF7, 0xF7, 0xF7, 0xFF]),
        stroke: Some(([0xD0, 0xD0, 0xD0, 0xFF], 1.0)),
        radius: 4.0,
    });
    let t = ctx.fit(text, LABEL_SIZE + 1.0, w - 16.0);
    ctx.text(area.cx(), area.cy(), &t, LABEL_SIZE + 1.0, TEXT, (HAlign::Center, VAlign::Middle));
}

fn cat_count(data: &ChartData) -> usize {
    let n = data.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    n.max(data.categories.len()).min(MAX_CATS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SeriesData;

    fn data(rows: &[&[Option<f64>]]) -> ChartData {
        ChartData {
            categories: vec!["A".into(), "B".into()],
            series: rows.iter().map(|values| SeriesData { values: values.to_vec(), ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn stacked_spans_accumulate_across_series() {
        let data = data(&[&[Some(10.0), Some(2.0)], &[Some(20.0), Some(3.0)]]);
        let (spans, lo, hi) = spans(&data, 2, ChartKind::ColumnStacked);
        assert_eq!(spans, vec![vec![(0.0, 10.0), (0.0, 2.0)], vec![(10.0, 30.0), (2.0, 5.0)]]);
        assert_eq!((lo, hi), (0.0, 30.0));
    }

    #[test]
    fn percentage_spans_accumulate_before_normalization() {
        let data = data(&[&[Some(30.0), Some(10.0)], &[Some(70.0), Some(30.0)]]);
        let (spans, lo, hi) = spans(&data, 2, ChartKind::ColumnStacked100);
        assert!((spans[0][0].1 - 0.3).abs() < 1e-9, "{:?}", spans[0][0]);
        assert!((spans[1][0].0 - 0.3).abs() < 1e-9, "{:?}", spans[1][0]);
        assert!((spans[1][0].1 - 1.0).abs() < 1e-9, "{:?}", spans[1][0]);
        assert!((spans[1][1].1 - 1.0).abs() < 1e-9, "{:?}", spans[1][1]);
        assert_eq!((lo, hi), (0.0, 1.0));
    }

    #[test]
    fn a_negative_percentage_stack_gets_a_signed_scale() {
        let data = data(&[&[Some(30.0)], &[Some(-10.0)]]);
        let (_, lo, hi) = spans(&data, 1, ChartKind::ColumnStacked100);
        assert_eq!((lo, hi), (-1.0, 1.0));
        let scale = scale_3d(lo, hi, true);
        assert_eq!((scale.min, scale.max), (-1.0, 1.0));
        assert!(scale.frac(-1.0) >= 0.0, "the negative share must not project below the plot");
    }

    #[test]
    fn negative_stacks_accumulate_below_zero() {
        let data = data(&[&[Some(-10.0)], &[Some(-20.0)]]);
        let (spans, lo, hi) = spans(&data, 1, ChartKind::BarStacked);
        assert_eq!(spans, vec![vec![(0.0, -10.0)], vec![(-10.0, -30.0)]]);
        assert_eq!((lo, hi), (-30.0, 0.0));
    }

    #[test]
    fn stacked_line_markers_share_the_stacked_scene() {
        assert!(is_stacked(ChartKind::LineStacked100Markers));
        assert!(is_100(ChartKind::LineStacked100Markers));
        let data = data(&[&[Some(30.0)], &[Some(70.0)]]);
        let (spans, _, _) = spans(&data, 1, ChartKind::LineStacked100Markers);
        assert!((spans[1][0].1 - 1.0).abs() < 1e-9, "{:?}", spans[1][0]);
    }

    #[test]
    fn pyramid_to_max_preview_says_it_is_unsupported() {
        let data = data(&[&[Some(10.0), Some(20.0)]]);
        let td = Chart3d { bar_shape: "pyramidToMax".into(), ..Default::default() };
        let chart = Chart {
            id: 1,
            kind: ChartKind::ColumnClustered,
            anchor: gridcraft_model::Anchor::default(),
            title: None,
            series: Vec::new(),
            legend: gridcraft_model::LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: false,
            style: 0,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat::default(),
            three_d: Some(td.clone()),
        };
        let measure = crate::ApproxMeasure;
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &measure,
            format: &chart.format,
            size: [400.0, 300.0],
            plot: None,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            ticks: Vec::new(),
        };
        super::render(&mut ctx, &chart, &data, Bx { x: 0.0, y: 0.0, w: 400.0, h: 300.0 }, &td);
        assert!(
            ctx.out.iter().any(|p| matches!(p, Prim::Text { text, .. } if text.contains("pyramidToMax"))),
            "the preview must state the unsupported shape instead of drawing a box"
        );
    }
    /// A horizontal bar's cylinder caps its value endpoint: the cap ellipse varies only across
    /// the bar's thickness and depth, while the body spans the bar's value length. The shared
    /// (vertical) cylinder instead lays the cap along the value axis.
    #[test]
    fn horizontal_cylinder_caps_the_value_endpoint() {
        let view = craft_drawingml::chart3d::View3D::default();
        let spans = vec![vec![(0.0, 1.0)]];
        let colors = vec![[20, 96, 130, 255]];
        let spec = render::Bars {
            plot: render::Rect::new(0.0, 0.0, 400.0, 300.0),
            view: &view,
            shading: render::Shading::new(None, None),
            spans: &spans,
            colors: &colors,
            horizontal: true,
            shape: render::BarShape::Cylinder,
        };
        let mesh = horizontal_cylinder_faces(&spec);
        let width = |face: &render::Face| match face {
            render::Face::Polygon { points, .. } => {
                let min = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
                let max = points.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
                max - min
            }
            _ => 0.0,
        };
        let cap = width(mesh.faces.first().expect("a cap and body"));
        let body = mesh.faces.iter().map(width).fold(0.0f64, f64::max);
        assert!(body > 300.0, "the body spans the value axis: {body}");
        assert!(cap < body * 0.25, "the cap sits across the bar, not along it: cap {cap}, body {body}");
    }

    #[test]
    fn a_negative_cylinder_caps_its_value_endpoint() {
        let view = craft_drawingml::chart3d::View3D::default();
        let spans = vec![vec![(0.0, -1.0)]];
        let colors = vec![[20, 96, 130, 255]];
        let plot = render::Rect::new(0.0, 0.0, 400.0, 300.0);
        let spec = render::Bars {
            plot,
            view: &view,
            shading: render::Shading::new(None, None),
            spans: &spans,
            colors: &colors,
            horizontal: true,
            shape: render::BarShape::Cylinder,
        };
        let mesh = horizontal_cylinder_faces(&spec);
        let projection = render::Projection::new(&view, plot);
        let depth = projection.depth_extent(&view);
        let center = projection.project(-1.0, 0.5, 0.02 + depth * 0.8)[0];
        let render::Face::Polygon { points, .. } = mesh.faces.first().expect("the value-end cap") else { panic!("cap is a polygon") };
        let min = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let max = points.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        assert!((min..=max).contains(&center), "the negative cap is at the value endpoint: {min}..{max}, want {center}");
    }

    #[test]
    fn distinct_series_own_their_3d_faces() {
        let chart = Chart {
            id: 1,
            kind: ChartKind::ColumnClustered,
            anchor: gridcraft_model::Anchor::default(),
            title: None,
            series: Vec::new(),
            legend: gridcraft_model::LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: false,
            style: 0,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat::default(),
            three_d: None,
        };
        let measure = crate::ApproxMeasure;
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &measure,
            format: &chart.format,
            size: [400.0, 300.0],
            plot: None,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            ticks: Vec::new(),
        };
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        ctx.out.push(Prim::Polygon { pts: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], fill: red, stroke: None });
        ctx.out.push(Prim::Polygon { pts: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], fill: blue, stroke: None });
        mark_owners(&mut ctx, 0, &[red, blue], None);
        assert_eq!(ctx.series_ranges, vec![(0, 1, 0), (1, 2, 1)]);
        // A colour shared by two series cannot name one of them.
        let mut shared = Ctx { out: Vec::new(), series_ranges: Vec::new(), ..ctx };
        shared.out.push(Prim::Polygon { pts: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], fill: red, stroke: None });
        mark_owners(&mut shared, 0, &[red, red], None);
        assert!(shared.series_ranges.is_empty());
    }

    #[test]
    fn three_d_data_labels_follow_the_enabled_switch() {
        let chart_for = |kind, data_labels| Chart {
            id: 1,
            kind,
            anchor: gridcraft_model::Anchor::default(),
            title: None,
            series: Vec::new(),
            legend: gridcraft_model::LegendPos::None,
            data_labels,
            data_table: None,
            gridlines: false,
            style: 0,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat::default(),
            three_d: Some(Chart3d::default()),
        };
        let data = data(&[&[Some(10.0), Some(20.0)]]);
        for kind in [ChartKind::Pie, ChartKind::LineMarkers, ChartKind::Area] {
            let measure = crate::ApproxMeasure;
            let count = |data_labels| {
                let chart = chart_for(kind, data_labels);
                let mut ctx = Ctx {
                    out: Vec::new(),
                    m: &measure,
                    format: &chart.format,
                    size: [400.0, 300.0],
                    plot: None,
                    pattern_ranges: Vec::new(),
                    series_ranges: Vec::new(),
                    ticks: Vec::new(),
                };
                render(&mut ctx, &chart, &data, Bx { x: 0.0, y: 0.0, w: 400.0, h: 300.0 }, chart.three_d.as_ref().unwrap());
                ctx.out.iter().filter(|p| matches!(p, Prim::Text { role, .. } if role == "data_labels")).count()
            };
            assert!(count(true) > count(false), "{kind:?} only draws labels when enabled");
            assert_eq!(count(false), 0, "{kind:?} must not draw labels when disabled");
        }
    }

    #[test]
    fn markers_and_area_faces_are_owned_by_their_series() {
        let chart = Chart {
            id: 1,
            kind: ChartKind::ColumnClustered,
            anchor: gridcraft_model::Anchor::default(),
            title: None,
            series: Vec::new(),
            legend: gridcraft_model::LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: false,
            style: 0,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat::default(),
            three_d: None,
        };
        let measure = crate::ApproxMeasure;
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &measure,
            format: &chart.format,
            size: [400.0, 300.0],
            plot: None,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            ticks: Vec::new(),
        };
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        ctx.out.push(Prim::Circle { cx: 1.0, cy: 1.0, r: 3.0, fill: Some(red), stroke: None });
        mark_owners(&mut ctx, 0, &[red, blue], None);
        assert_eq!(ctx.series_ranges, vec![(0, 1, 0)], "an isolated marker gains its own owner");

        let fill = render::mix(blue, [255, 255, 255, 255], 0.05);
        ctx.out.push(Prim::Polygon { pts: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], fill, stroke: None });
        mark_fill_owners(&mut ctx, 1, &[fill]);
        assert_eq!(ctx.series_ranges, vec![(0, 1, 0), (1, 2, 0)], "an area face matches the mixed fill it emits");
    }

    #[test]
    fn a_pie_owns_every_slice_with_its_first_series() {
        let chart = Chart {
            id: 1,
            kind: ChartKind::Pie,
            anchor: gridcraft_model::Anchor::default(),
            title: None,
            series: Vec::new(),
            legend: gridcraft_model::LegendPos::None,
            data_labels: false,
            data_table: None,
            gridlines: false,
            style: 0,
            hole_size: 75,
            first_slice_angle: 0,
            x_title: None,
            y_title: None,
            source: None,
            by_rows: false,
            pivot: None,
            format: gridcraft_model::ChartFormat::default(),
            three_d: Some(Chart3d::default()),
        };
        let data = data(&[&[Some(10.0), Some(20.0)]]);
        let measure = crate::ApproxMeasure;
        let mut ctx = Ctx {
            out: Vec::new(),
            m: &measure,
            format: &chart.format,
            size: [400.0, 300.0],
            plot: None,
            pattern_ranges: Vec::new(),
            series_ranges: Vec::new(),
            ticks: Vec::new(),
        };
        pie3d(&mut ctx, &chart, &data, Bx { x: 0.0, y: 0.0, w: 400.0, h: 300.0 }, chart.three_d.as_ref().unwrap());
        assert!(!ctx.series_ranges.is_empty());
        assert!(ctx.series_ranges.iter().all(|range| range.2 == 0), "every pie face belongs to series 0");
    }
}
