//! 3-D chart rendering: an isometric/perspective projection of the plot box and the kinds Excel
//! draws in 3-D (columns, bars, lines, areas and pie). Shapes are painted back to front; the
//! chart's `a:sp3d` bevel/material/lighting and `a:scene3d` change the face shading, and
//! `c:view3D` sets the angle and depth.

use super::frame::{axis_titles, frame, AxisUnit, Bx, CatAxis, ValAxis};
use super::legend::cat_label;
use super::{
    nice_scale, Chart, ChartData, ChartKind, Ctx, Fmt, HAlign, LABEL_SIZE, MAX_CATS, MAX_SERIES, Prim, Rgba, TEXT, VAlign, WHITE,
};
use crate::axis::clean;
use gridcraft_model::Chart3d;
use crate::resolve::MAX_POINTS;

use std::f32::consts::TAU;

pub(super) fn render(ctx: &mut Ctx, chart: &Chart, data: &ChartData, mut area: Bx, td: &Chart3d) {
    area = axis_titles(ctx, chart, area);
    if !area.ok() {
        return;
    }
    use ChartKind::*;
    match chart.kind {
        ColumnClustered | ColumnStacked | ColumnStacked100 | BarClustered | BarStacked | BarStacked100 => {
            bars(ctx, chart, data, area, td);
        }
        Line | LineMarkers | LineStacked | LineStacked100 | LineStacked100Markers => lines(ctx, chart, data, area, td),
        Area | AreaStacked | AreaStacked100 => areas(ctx, chart, data, area, td),
        Pie => pie3d(ctx, chart, data, area, td),
        _ => notice(ctx, chart, data, area, "3-D view isn't available for this chart type."),
    }
}

/// Where a point of the unit cube lands in the plot rectangle.
struct Proj {
    ox: f32,
    oy: f32,
    scale: f32,
    cx: f32,
    cy: f32,
    cos_y: f32,
    sin_y: f32,
    cos_x: f32,
    sin_x: f32,
    /// Perspective strength: 0 is orthographic, larger values shrink the far side.
    k: f32,
}

impl Proj {
    fn new(plot: Bx, td: &Chart3d) -> Self {
        let ry = f32::from(td.view.rot_y).to_radians();
        let rx = f32::from(td.view.rot_x).to_radians();
        let (cos_y, sin_y, cos_x, sin_x) = (ry.cos(), ry.sin(), rx.cos(), rx.sin());
        // Excel's perspective is 0–120°; right-angle axes are orthographic.
        let k = if td.view.right_angle_axes { 0.0 } else { f32::from(td.view.perspective.unwrap_or(30)).min(120.0) / 120.0 * 0.55 };
        let raw = |u: f32, v: f32, d: f32| -> (f32, f32) {
            // Rotate around the vertical axis, then the horizontal one.
            let x = u * cos_y + d * sin_y;
            let z = -u * sin_y + d * cos_y;
            let y = v * cos_x - z * sin_x;
            // Foreshorten points further from the camera.
            let f = 1.0 / (1.0 + k * (z + 0.5)).max(0.2);
            (x * f, y * f)
        };
        let mut min = (f32::INFINITY, f32::INFINITY);
        let mut max = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for &u in &[0.0f32, 1.0] {
            for &v in &[0.0f32, 1.0] {
                for &d in &[0.0f32, 1.0] {
                    let (x, y) = raw(u, v, d);
                    min = (min.0.min(x), min.1.min(y));
                    max = (max.0.max(x), max.1.max(y));
                }
            }
        }
        let span = ((max.0 - min.0).max(1e-3), (max.1 - min.1).max(1e-3));
        let scale = (plot.w / span.0).min(plot.h / span.1) * if k > 0.0 { 0.88 } else { 0.86 };
        Proj {
            ox: (min.0 + max.0) / 2.0,
            oy: (min.1 + max.1) / 2.0,
            scale,
            cx: plot.cx(),
            cy: plot.cy(),
            cos_y,
            sin_y,
            cos_x,
            sin_x,
            k,
        }
    }

    fn p(&self, u: f32, v: f32, d: f32) -> [f32; 2] {
        let x = u * self.cos_y + d * self.sin_y;
        let z = -u * self.sin_y + d * self.cos_y;
        let y = v * self.cos_x - z * self.sin_x;
        let f = 1.0 / (1.0 + self.k * (z + 0.5)).max(0.2);
        let (x, y) = (x * f, y * f);
        [self.cx + (x - self.ox) * self.scale, self.cy - (y - self.oy) * self.scale]
    }
}

/// Face shading from the chart's `a:scene3d` light rig and `a:sp3d` material.
struct Lighting {
    top: f32,
    side: f32,
    front: f32,
    bevel: bool,
}

impl Lighting {
    fn new(td: &Chart3d) -> Self {
        let (mut top, mut side, mut front) = (1.18f32, 0.74f32, 1.0f32);
        if let Some(scene) = &td.scene {
            match scene.light.direction.as_str() {
                "t" | "tl" | "tr" => {
                    top += 0.10;
                    front -= 0.04;
                }
                "b" | "bl" | "br" => {
                    top -= 0.14;
                    front += 0.06;
                }
                "l" => side += 0.10,
                "r" => side -= 0.10,
                _ => {}
            }
            match scene.light.rig.as_str() {
                "harsh" | "contrasting" | "glow" | "sunrise" | "sunset" => {
                    top += 0.10;
                    side -= 0.10;
                }
                "flat" | "flood" | "balanced" => {
                    top = 1.05;
                    side = 0.92;
                }
                _ => {}
            }
        }
        if let Some(material) = td.format.as_ref().and_then(|f| f.material.as_deref()) {
            match material {
                "metal" | "legacyMetal" | "softmetal" => {
                    top += 0.06;
                    side -= 0.14;
                }
                "clear" | "translucentPowder" => {
                    top -= 0.05;
                    side += 0.12;
                }
                "matte" | "legacyMatte" | "warmMatte" | "powder" => {
                    top = top.min(1.08);
                    side = side.max(0.78);
                }
                _ => {}
            }
        }
        let bevel = td
            .format
            .as_ref()
            .and_then(|f| f.bevel_top.as_ref())
            .is_some_and(|b| b.width > 0.0 && b.height > 0.0);
        Self { top: top.clamp(0.45, 1.55), side: side.clamp(0.35, 1.35), front: front.clamp(0.7, 1.2), bevel }
    }
}

fn shade(c: Rgba, f: f32) -> Rgba {
    let k = |v: u8| ((f32::from(v) * f).clamp(0.0, 255.0)) as u8;
    [k(c[0]), k(c[1]), k(c[2]), c[3]]
}

fn mix(c: Rgba, toward: Rgba, t: f32) -> Rgba {
    let k = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t.clamp(0.0, 1.0)) as u8;
    [k(c[0], toward[0]), k(c[1], toward[1]), k(c[2], toward[2]), c[3]]
}

fn poly(ctx: &mut Ctx, pts: Vec<[f32; 2]>, fill: Rgba, stroke: Option<(Rgba, f32)>) {
    if pts.len() >= 3 && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        ctx.out.push(Prim::Polygon { pts, fill, stroke });
    }
}

fn cat_count(data: &ChartData) -> usize {
    let n = data.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    n.max(data.categories.len()).min(MAX_CATS)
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
fn spans(data: &ChartData, n: usize, kind: ChartKind) -> (Vec<Vec<(f64, f64)>>, f64, f64) {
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
                let (b, t): (f64, f64) = out[si][j];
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
        // Stacked values are accumulated per series above; unstacked ones use the raw extremes.
        lo = 0.0f64.min(lo);
        hi = 0.0f64.max(hi);
    }
    (out, lo, hi)
}

fn bars(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let horizontal = matches!(chart.kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
    let (spans, lo, hi) = spans(data, n, chart.kind);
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
    let proj = Proj::new(plot, td);
    let light = Lighting::new(td);
    // `c:view3D/c:depthPercent` lengthens the depth axis.
    let depth = 0.72 * (f32::from(td.view.depth_percent) / 100.0).clamp(0.2, 2.0);
    let slot = depth / nser as f32;
    // Far series first.
    for si in (0..nser).rev() {
        let Some(s) = data.series.get(si) else { continue };
        let z0 = 0.08 + slot * si as f32;
        let z1 = z0 + slot * 0.86;
        let front = shade(s.color, light.front);
        let top_fill = shade(front, light.top * 1.08);
        let side_fill = shade(front, light.side);
        for j in 0..n {
            let (base, top) = spans.get(si).and_then(|r| r.get(j)).copied().unwrap_or((0.0, 0.0));
            let (v0, v1) = if horizontal { (scale.frac(base), scale.frac(top)) } else { (scale.frac(base), scale.frac(top)) };
            let (c0, c1) = ((j as f32 + 0.16) / n as f32, (j as f32 + 0.84) / n as f32);
            let (u0, u1, w0, w1) = if horizontal { (v0.min(v1), v0.max(v1), c0, c1) } else { (c0, c1, v0.min(v1), v0.max(v1)) };
            if u1 - u0 <= 0.0 || w1 - w0 <= 0.0 {
                continue;
            }
            // Top face: the bar's end, from its front to its back edge.
            poly(
                ctx,
                vec![proj.p(u0, w1, z0), proj.p(u1, w1, z0), proj.p(u1, w1, z1), proj.p(u0, w1, z1)],
                top_fill,
                None,
            );
            // Side face: the right/back edge.
            poly(
                ctx,
                vec![proj.p(u1, w0, z0), proj.p(u1, w1, z0), proj.p(u1, w1, z1), proj.p(u1, w0, z1)],
                side_fill,
                None,
            );
            // Front face.
            poly(
                ctx,
                vec![proj.p(u0, w0, z0), proj.p(u1, w0, z0), proj.p(u1, w1, z0), proj.p(u0, w1, z0)],
                front,
                Some((WHITE, 0.75)),
            );
            if light.bevel {
                // `a:bevelT` lifts the top face's rim: an inset highlight on the end face.
                let (iu, iw) = ((u1 - u0) * 0.16, (w1 - w0) * 0.16);
                poly(
                    ctx,
                    vec![
                        proj.p(u0 + iu, w1 - iw, z0),
                        proj.p(u1 - iu, w1 - iw, z0),
                        proj.p(u1 - iu, w1 - iw, z1 * 0.7 + z0 * 0.3),
                        proj.p(u0 + iu, w1 - iw, z1 * 0.7 + z0 * 0.3),
                    ],
                    shade(top_fill, 1.12),
                    None,
                );
            }
            if chart.data_labels && n <= 200 {
                let [x, y] = proj.p((u0 + u1) / 2.0, w1, z0);
                let label = fmt.format(top, Some(scale.step));
                ctx.text(x, y - 2.0, &label, LABEL_SIZE, TEXT, (HAlign::Center, VAlign::Bottom));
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
    let (spans, lo, hi) = spans(data, n, chart.kind);
    let scale = nice_scale(lo, hi, false);
    let fmt = Fmt::new(data.series.first().map_or("General", |s| s.number_format.as_str()));
    let plot = frame(ctx, area, CatAxis::Labels(&labels(data, n), &[]), &ValAxis { scale, fmt: &fmt, unit: AxisUnit::of(&chart.format.y_axis) }, None, false, chart);
    if !plot.ok() {
        return;
    }
    let proj = Proj::new(plot, td);
    for si in (0..nser).rev() {
        let Some(s) = data.series.get(si) else { continue };
        let d = if nser == 1 { 0.45 } else { 0.1 + 0.8 * si as f32 / (nser - 1) as f32 };
        let mut run: Vec<[f32; 2]> = Vec::new();
        for j in 0..n {
            let (_, top) = spans.get(si).and_then(|r| r.get(j)).copied().unwrap_or((0.0, 0.0));
            if s.values.get(j).is_some_and(Option::is_none) {
                if run.len() >= 2 {
                    ctx.line(std::mem::take(&mut run), s.color, 2.25);
                } else {
                    run.clear();
                }
                continue;
            }
            let u = (j as f32 + 0.5) / n as f32;
            run.push(proj.p(u, scale.frac(top), d));
            if run.len() > MAX_POINTS {
                run.remove(0);
            }
        }
        if run.len() >= 2 {
            ctx.line(run, s.color, 2.25);
        }
    }
}

fn areas(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let n = cat_count(data);
    let nser = data.series.len().min(MAX_SERIES);
    if n == 0 || nser == 0 {
        return;
    }
    let (spans, lo, hi) = spans(data, n, chart.kind);
    let scale = nice_scale(lo, hi, true);
    let fmt = Fmt::new(data.series.first().map_or("General", |s| s.number_format.as_str()));
    let plot = frame(ctx, area, CatAxis::Labels(&labels(data, n), &[]), &ValAxis { scale, fmt: &fmt, unit: AxisUnit::of(&chart.format.y_axis) }, None, false, chart);
    if !plot.ok() {
        return;
    }
    let proj = Proj::new(plot, td);
    for si in (0..nser).rev() {
        let Some(s) = data.series.get(si) else { continue };
        let d = if nser == 1 { 0.45 } else { 0.1 + 0.8 * si as f32 / (nser - 1) as f32 };
        let mut pts: Vec<[f32; 2]> = Vec::with_capacity(n * 2);
        for j in 0..n {
            let (base, top) = spans.get(si).and_then(|r| r.get(j)).copied().unwrap_or((0.0, 0.0));
            pts.push(proj.p((j as f32 + 0.5) / n as f32, scale.frac(top), d));
            let _ = base;
        }
        for j in (0..n).rev() {
            let (base, _) = spans.get(si).and_then(|r| r.get(j)).copied().unwrap_or((0.0, 0.0));
            pts.push(proj.p((j as f32 + 0.5) / n as f32, scale.frac(base), d));
        }
        poly(ctx, pts, mix(s.color, WHITE, 0.05), Some((shade(s.color, 0.8), 1.0)));
    }
}

fn pie3d(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, td: &Chart3d) {
    let Some(s) = data.series.first() else { return };
    let n = s.values.len().min(MAX_CATS);
    let vals: Vec<f64> = (0..n).map(|j| s.values.get(j).copied().flatten().unwrap_or(0.0).max(0.0)).collect();
    let total: f64 = vals.iter().sum();
    if !(total > 0.0) {
        return;
    }
    let rx = (area.w * 0.36).min((area.h * 0.72) * 1.6).max(8.0);
    let ry = rx * 0.45;
    let depth = (area.h * 0.06).clamp(4.0, 28.0) * (f32::from(td.view.depth_percent) / 100.0).clamp(0.4, 2.0);
    let cx = area.cx();
    let top_cy = area.cy() - depth * 0.35;
    let mut a = f32::from(chart.first_slice_angle).to_radians() - std::f32::consts::FRAC_PI_2;
    let mut wedges = Vec::with_capacity(n);
    for (j, v) in vals.iter().enumerate() {
        let sweep = (v / total) as f32 * TAU;
        wedges.push((j, a, a + sweep));
        a += sweep;
    }
    // The visible side wall: the front half of every wedge's outer arc.
    for (j, a0, a1) in &wedges {
        let color = shade(super::legend::point_color(data, *j), 0.62);
        let steps = (((a1 - a0).abs() / 0.12).ceil() as usize).clamp(2, 96);
        let mut bottom = Vec::with_capacity(steps + 1);
        let mut top = Vec::with_capacity(steps + 1);
        for k in 0..=steps {
            let t = *a0 + (*a1 - *a0) * k as f32 / steps as f32;
            let (x, y) = (cx + rx * t.cos(), top_cy + ry * t.sin());
            top.push([x, y]);
            bottom.push([x, y + depth]);
        }
        let mut hex = bottom.clone();
        hex.extend(top.iter().rev().copied());
        poly(ctx, hex, color, None);
    }
    // The top ellipse: draw every wedge from the back half to the front.
    let mut order: Vec<(f32, usize)> =
        wedges.iter().enumerate().map(|(i, (_, a0, a1))| (((a0 + a1) / 2.0).sin(), i)).collect();
    order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, i) in order {
        let (j, a0, a1) = wedges[i];
        let color = super::legend::point_color(data, j);
        let steps = (((a1 - a0).abs() / 0.08).ceil() as usize).clamp(2, 160);
        let mut pts = vec![[cx, top_cy]];
        for k in 0..=steps {
            let t = a0 + (a1 - a0) * k as f32 / steps as f32;
            pts.push([cx + rx * t.cos(), top_cy + ry * t.sin()]);
        }
        poly(ctx, pts, color, Some((WHITE, 0.75)));
    }
    // A soft rim where the top meets the wall.
    let mut rim = Vec::with_capacity(48);
    for k in 0..=32 {
        let t = std::f32::consts::PI * k as f32 / 32.0;
        rim.push([cx + rx * t.cos(), top_cy + ry * t.sin()]);
    }
    ctx.line(rim, shade(s.color, 0.7), 1.0);
}

fn notice(ctx: &mut Ctx, chart: &Chart, data: &ChartData, area: Bx, text: &str) {
    let _ = (chart, data);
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
