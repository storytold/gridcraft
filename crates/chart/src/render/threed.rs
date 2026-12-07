//! 3-D chart layout: axes/categories stay chart work; the projection, shading and back-to-front
//! geometry come from `craft_drawingml::chart3d::render`, shared with every other chart renderer.

use super::frame::{axis_titles, frame, AxisUnit, Bx, CatAxis, ValAxis};
use super::legend::cat_label;
use super::{
    nice_scale, Chart, ChartData, ChartKind, Ctx, Fmt, HAlign, LABEL_SIZE, MAX_CATS, MAX_SERIES, Prim, Rgba, TEXT, VAlign,
};
use crate::axis::clean;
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

fn is_stacked(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::ColumnStacked | ChartKind::ColumnStacked100 | ChartKind::BarStacked | ChartKind::BarStacked100
            | ChartKind::LineStacked | ChartKind::LineStacked100 | ChartKind::AreaStacked | ChartKind::AreaStacked100
    )
}

fn is_100(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::ColumnStacked100 | ChartKind::BarStacked100 | ChartKind::LineStacked100 | ChartKind::AreaStacked100
    )
}

/// Per-series (base, top) values for every category, stacked where the kind stacks.
pub(super) fn spans(data: &ChartData, n: usize, kind: ChartKind) -> (Vec<Vec<(f64, f64)>>, f64, f64) {
    let stacked = is_stacked(kind);
    let pct = is_100(kind);
    let nser = data.series.len().min(MAX_SERIES);
    let mut out: Vec<Vec<(f64, f64)>> = vec![vec![(0.0, 0.0); n]; nser];
    let mut lo = 0.0f64;
    let mut hi = 0.0f64;
    for (si, s) in data.series.iter().take(nser).enumerate() {
        for j in 0..n {
            let v = s.values.get(j).copied().flatten().unwrap_or(0.0);
            let v = clean(v);
            if pct {
                let total: f64 = data
                    .series
                    .iter()
                    .take(nser)
                    .filter_map(|x| x.values.get(j).copied().flatten())
                    .map(clean)
                    .filter(|v| *v > 0.0)
                    .sum();
                let share = if total > 0.0 { v.max(0.0) / total } else { 0.0 };
                out[si][j] = (0.0, share);
                hi = hi.max(share);
            } else if stacked {
                let (b, t) = out[si][j];
                let base = if v >= 0.0 { b.max(t) } else { b.min(t) };
                let top = base + v;
                out[si][j] = (base, top);
                lo = lo.min(top).min(base);
                hi = hi.max(top).max(base);
            } else {
                out[si][j] = (0.0, v);
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    if !stacked && !pct {
        lo = 0.0f64.min(lo);
        hi = 0.0f64.max(hi);
    }
    (out, lo, hi)
}

/// The normalized (0–1) spans and a projection shared by the faces and data labels.
fn normalized(data: &ChartData, chart: &Chart, n: usize, scale: &crate::axis::Scale) -> Vec<Vec<(f64, f64)>> {
    let (spans, _, _) = spans(data, n, chart.kind);
    spans.into_iter().map(|row| row.into_iter().map(|(b, t)| (f64::from(scale.frac(b)), f64::from(scale.frac(t)))).collect()).collect()
}

fn bars(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let horizontal = matches!(chart.kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
    let (_, lo, hi) = spans(data, n, chart.kind);
    let scale = nice_scale(lo, hi, true);
    let fmt = Fmt::new(data.series.first().map_or("General", |s| s.number_format.as_str()));
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels(data, n), &[]),
        &ValAxis { scale, fmt: &fmt, unit: AxisUnit::of(&chart.format.y_axis) },
        None,
        horizontal,
        chart,
    );
    if !plot.ok() {
        return;
    }
    let model_view = view(td);
    let model_scene = scene(td);
    let model_shape = shape(td);
    let spans = normalized(data, chart, n, &scale);
    let colors: Vec<Rgba> = data.series.iter().take(nser).map(|s| s.color).collect();
    let bar_shape = match td.bar_shape.as_str() {
        "cylinder" => render::BarShape::Cylinder,
        "cone" => render::BarShape::Cone,
        "coneToMax" => render::BarShape::ConeToMax,
        "pyramid" => render::BarShape::Pyramid,
        _ => render::BarShape::Box,
    };
    let mesh = render::bar_faces(&render::Bars {
        plot: rect(plot),
        view: &model_view,
        shading: render::Shading::new(model_shape.as_ref(), model_scene.as_ref()),
        spans: &spans,
        colors: &colors,
        horizontal,
        shape: bar_shape,
    });
    emit(ctx, mesh);
    // Data labels ride on the end face's centre.
    if chart.data_labels && n <= 200 {
        let projection = render::Projection::new(&model_view, rect(plot));
        let depth = projection.depth_extent(&model_view);
        let slot = depth / nser as f64;
        for si in 0..nser {
            let Some(row) = spans.get(si) else { continue };
            for (j, &(_, top)) in row.iter().enumerate() {
                let (u0, u1) = ((j as f64 + 0.16) / n as f64, (j as f64 + 0.84) / n as f64);
                let z0 = 0.08 + slot * si as f64;
                let [x, y] = if horizontal {
                    projection.project(top, (j as f64 + 0.84) / n as f64, z0)
                } else {
                    projection.project((u0 + u1) / 2.0, top, z0)
                };
                let base = data.series.get(si).and_then(|s| s.values.get(j)).copied().flatten().unwrap_or(0.0);
                let label = fmt.format(clean(base), Some(scale.step));
                ctx.text(x as f32, y as f32 - 2.0, &label, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
            }
        }
    }
}

fn lines(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let (_, lo, hi) = spans(data, n, chart.kind);
    let scale = nice_scale(lo, hi, false);
    let fmt = Fmt::new(data.series.first().map_or("General", |s| s.number_format.as_str()));
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels(data, n), &[]),
        &ValAxis { scale, fmt: &fmt, unit: AxisUnit::of(&chart.format.y_axis) },
        None,
        false,
        chart,
    );
    if !plot.ok() {
        return;
    }
    let model_view = view(td);
    // A gap (a missing point) starts a new run.
    let mut series = Vec::with_capacity(nser);
    for s in data.series.iter().take(nser) {
        let mut points = Vec::with_capacity(n);
        for j in 0..n {
            let value = s.values.get(j).copied().flatten();
            if value.is_none() {
                if points.len() >= 2 {
                    series.push(render::LineSeries { points: std::mem::take(&mut points), color: s.color });
                } else {
                    points.clear();
                }
                continue;
            }
            points.push(((j as f64 + 0.5) / n as f64, f64::from(scale.frac(clean(value.unwrap_or(0.0))))));
            if points.len() > MAX_POINTS {
                points.remove(0);
            }
        }
        if points.len() >= 2 {
            series.push(render::LineSeries { points, color: s.color });
        }
    }
    emit(ctx, render::line_faces(rect(plot), &model_view, &series, 2.25));
}

fn areas(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let (_, lo, hi) = spans(data, n, chart.kind);
    let scale = nice_scale(lo, hi, true);
    let fmt = Fmt::new(data.series.first().map_or("General", |s| s.number_format.as_str()));
    let plot = frame(
        ctx,
        area,
        CatAxis::Labels(&labels(data, n), &[]),
        &ValAxis { scale, fmt: &fmt, unit: AxisUnit::of(&chart.format.y_axis) },
        None,
        false,
        chart,
    );
    if !plot.ok() {
        return;
    }
    let model_view = view(td);
    let model_scene = scene(td);
    let model_shape = shape(td);
    let spans = normalized(data, chart, n, &scale);
    let colors: Vec<Rgba> = data.series.iter().take(nser).map(|s| s.color).collect();
    emit(
        ctx,
        render::area_faces(
            rect(plot),
            &model_view,
            &spans,
            &colors,
            render::Shading::new(model_shape.as_ref(), model_scene.as_ref()),
        ),
    );
}

fn pie3d(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let Some(s) = data.series.first() else { return };
    let n = s.values.len().min(MAX_CATS);
    let values: Vec<f64> = (0..n).map(|j| s.values.get(j).copied().flatten().unwrap_or(0.0).max(0.0)).collect();
    let colors: Vec<Rgba> = (0..n).map(|j| super::legend::point_color(data, j)).collect();
    let model_view = view(td);
    emit(ctx, render::pie_faces(rect(area), &model_view, &values, &colors, f64::from(chart.first_slice_angle)));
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
