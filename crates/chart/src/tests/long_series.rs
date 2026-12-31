//! Charts with more categories than pixels: every point is drawn (none is cut at a fixed count),
//! and shapes closer than a pixel are merged per pixel column without changing the picture.

use gridcraft_model::{Chart, ChartKind, LegendPos};

use super::{assert_sane, chart, series};
use crate::render::UNMERGED;
use crate::*;

const W: u32 = 640;
const H: u32 = 400;
const STOCK: Rgba = [0x40, 0x40, 0x40, 0xFF];
const UP: Rgba = [0x3E, 0x9B, 0x5F, 0xFF];
const DOWN: Rgba = [0xD6, 0x4F, 0x45, 0xFF];
const BLUE: Rgba = [20, 96, 130, 255];
const ORANGE: Rgba = [200, 80, 40, 255];

/// `kind` with nothing around the plot but the axes.
fn plain(kind: ChartKind) -> Chart {
    let mut c = chart(kind);
    c.title = None;
    c.x_title = None;
    c.y_title = None;
    c.legend = LegendPos::None;
    c.data_labels = false;
    c.gridlines = false;
    c
}

fn data(series: Vec<SeriesData>) -> ChartData {
    ChartData { category_levels: vec![], palette: vec![], categories: vec![], series }
}

fn draw(c: &Chart, d: &ChartData) -> Vec<Prim> {
    let p = render(c, d, W as f32, H as f32, &ApproxMeasure);
    assert_sane(&p, W as f32, H as f32);
    p
}

/// Whether pixel `p` is `color` laid over white with at least a third of its coverage (an
/// anti-aliased hairline is a lighter tint of its colour).
fn tinted(p: &[u8], color: Rgba) -> bool {
    let cover: Vec<f32> = p.iter().zip(color).take(3).filter(|(_, c)| *c < 225).map(|(v, c)| (255.0 - *v as f32) / (255.0 - c as f32)).collect();
    let (lo, hi) = cover.iter().fold((f32::MAX, f32::MIN), |(lo, hi), a| (lo.min(*a), hi.max(*a)));
    !cover.is_empty() && lo >= 0.33 && hi - lo <= 0.2
}

/// Whether a pixel of `color` lies in the box `x0..x1` × `y0..y1` (fractions of the image).
fn shows(img: &[u8], color: Rgba, (x0, x1, y0, y1): (f32, f32, f32, f32)) -> bool {
    let (w, h) = (W as f32, H as f32);
    ((y0 * h) as usize..(y1 * h) as usize).any(|y| {
        ((x0 * w) as usize..(x1 * w) as usize).any(|x| {
            let i = (y * W as usize + x) * 4;
            img.get(i..i + 4).is_some_and(|p| tinted(p, color))
        })
    })
}

/// `n` values of 1 with `last` at the end.
fn spike(n: usize, last: f64) -> Vec<f64> {
    let mut v = vec![1.0; n];
    v[n - 1] = last;
    v
}

/// [`spike`] with the same value first too, so a chart cut short has the same value axis.
fn spikes(n: usize, top: f64) -> Vec<f64> {
    let mut v = spike(n, top);
    v[0] = top;
    v
}

#[test]
fn the_last_of_30000_points_is_drawn() {
    let n = 30_000;
    let right_top = (0.9, 1.0, 0.0, 0.35);
    let shown = |kind: ChartKind, d: &ChartData, color: Rgba, region| {
        let img = rasterize(&draw(&plain(kind), d), W, H, [255; 4]);
        assert!(shows(&img, color, region), "{kind:?}: the last of {n} points is missing");
        img
    };
    for kind in [ChartKind::Line, ChartKind::ColumnClustered] {
        shown(kind, &data(vec![series("S", &spikes(n, 100.0), BLUE, kind)]), BLUE, right_top);
    }
    // An area's last point is a sliver too thin to paint: its outline has to reach it.
    let area = draw(&plain(ChartKind::Area), &data(vec![series("S", &spikes(n, 100.0), BLUE, ChartKind::Area)]));
    let tip = area.iter().any(|p| match p {
        Prim::Polygon { pts, .. } => pts.iter().any(|q| q[0] > 0.9 * W as f32 && q[1] < 0.35 * H as f32),
        _ => false,
    });
    assert!(tip, "Area: the last of {n} points is missing");
    let combo = data(vec![series("C", &spikes(n, 50.0), BLUE, ChartKind::Combo), series("L", &spikes(n, 100.0), ORANGE, ChartKind::Combo)]);
    shown(ChartKind::Combo, &combo, ORANGE, right_top);
    // Horizontal bars: the last category is at the top, its bar reaches right.
    shown(ChartKind::BarClustered, &data(vec![series("S", &spikes(n, 100.0), BLUE, ChartKind::BarClustered)]), BLUE, (0.6, 1.0, 0.0, 0.12));
    // Stock: open, high, low, close; only the first and last highs stand out.
    let flat = |v: f64| series("S", &vec![v; n], BLUE, ChartKind::Stock);
    let stock = data(vec![flat(1.0), series("H", &spikes(n, 100.0), BLUE, ChartKind::Stock), flat(0.5), flat(1.0)]);
    shown(ChartKind::Stock, &stock, STOCK, right_top);
    // Waterfall: up and back down at the start, small steps around zero, then a jump at the end.
    let mut steps: Vec<f64> = (0..n).map(|j| if j % 2 == 0 { 1.0 } else { -1.0 }).collect();
    (steps[0], steps[1], steps[n - 1]) = (100.0, -100.0, 10_000.0);
    shown(ChartKind::Waterfall, &data(vec![series("W", &steps, BLUE, ChartKind::Waterfall)]), UP, (0.85, 1.0, 0.0, 0.35));
    // Pareto sorts the largest category first; the bars after it are low.
    let img = shown(ChartKind::Pareto, &data(vec![series("P", &spike(n, 100.0), BLUE, ChartKind::Pareto)]), BLUE, (0.0, 0.3, 0.0, 0.35));
    assert!(!shows(&img, BLUE, (0.4, 0.9, 0.0, 0.35)), "Pareto: the bars are scaled to the last, tallest one");
    // Funnel: only the last (bottom) bar is wide.
    let img = shown(ChartKind::Funnel, &data(vec![series("F", &spike(n, 100.0), BLUE, ChartKind::Funnel)]), BLUE, (0.85, 0.98, 0.9, 1.0));
    assert!(!shows(&img, BLUE, (0.85, 0.98, 0.3, 0.7)), "Funnel: the bars are scaled to the last, widest one");
    // Pie: the last slice is half the pie.
    let pie = draw(&plain(ChartKind::Pie), &data(vec![series("P", &spike(n, (n - 1) as f64), BLUE, ChartKind::Pie)]));
    let largest = pie.iter().filter_map(|p| if let Prim::Wedge { a0, a1, .. } = p { Some(a1 - a0) } else { None }).fold(0.0f32, f32::max);
    assert!(largest > 3.0, "Pie: the last slice is missing (largest {largest})");
}

#[test]
fn a_pie_of_slices_too_thin_to_draw_alone_still_closes() {
    // 100,000 equal slices are 6e-5 radians each, too thin for a wedge of their own.
    let d = data(vec![series("P", &vec![1.0; 100_000], BLUE, ChartKind::Pie)]);
    let prims = draw(&plain(ChartKind::Pie), &d);
    let wedges: Vec<f32> = prims.iter().filter_map(|p| if let Prim::Wedge { a0, a1, .. } = p { Some(a1 - a0) } else { None }).collect();
    let cover: f32 = wedges.iter().sum();
    assert!((cover - std::f32::consts::TAU).abs() < 0.01, "the slices cover {cover} radians");
    assert!(wedges.len() < 5_000, "{} wedges", wedges.len());
    // And the fill shows: no white separators cover the thin slices.
    let img = rasterize(&prims, W, H, [255; 4]);
    let (cx, cy) = (W as usize / 2, H as usize / 2);
    let white = (0..8).filter(|k| {
        let ang = *k as f32 * std::f32::consts::TAU / 8.0 + 0.3;
        let (x, y) = ((cx as f32 + 80.0 * ang.sin()) as usize, (cy as f32 - 80.0 * ang.cos()) as usize);
        let i = (y * W as usize + x) * 4;
        img[i..i + 3].iter().all(|v| *v > 230)
    });
    assert_eq!(white.count(), 0, "the pie is painted, not white");
}

#[test]
fn thin_pie_slices_advance_the_next_visible_wedge() {
    let count = 99_998;
    let mut values = vec![0.003 / f64::from(count); count as usize + 2];
    values[0] = 0.987;
    values[count as usize + 1] = 0.01;
    let d = data(vec![series("P", &values, BLUE, ChartKind::Pie)]);
    let prims = draw(&plain(ChartKind::Pie), &d);
    let next_angle = prims
        .iter()
        .rev()
        .find_map(|p| match p {
            Prim::Wedge { a0, a1, .. } if a1 - a0 > 0.05 => Some(*a0),
            _ => None,
        })
        .expect("the final slice is visible");
    let expected = 0.99 * std::f32::consts::TAU;
    assert!((next_angle - expected).abs() < 1e-5, "the final wedge starts at {next_angle}, expected {expected}");
}

#[test]
fn thin_pie_slices_with_visible_arcs_are_drawn() {
    let d = data(vec![series("P", &vec![1.0; 100_000], BLUE, ChartKind::Pie)]);
    // At this chart size each slice reaches a full unit of outer arc despite its small angle.
    let prims = render(&plain(ChartKind::Pie), &d, 40_000.0, 40_000.0, &ApproxMeasure);
    let cover: f64 = prims.iter().filter_map(|p| if let Prim::Wedge { a0, a1, .. } = p { Some(f64::from(a1 - a0)) } else { None }).sum();
    assert!((cover - std::f64::consts::TAU).abs() < 0.01, "the slices cover {cover} radians");
}

#[test]
fn merged_shapes_keep_the_picture_with_fewer_shapes() {
    let n = 5_000;
    let wave = |j: usize, k: f64| 50.0 + 20.0 * (j as f64 / 300.0).sin() + k;
    let col = |v: Vec<f64>, kind| series("S", &v, BLUE, kind);
    let ohlc = |k| {
        let open: Vec<f64> = (0..n).map(|j| wave(j, 0.0)).collect();
        let close: Vec<f64> = (0..n).map(|j| wave(j, if j % 2 == 0 { 1.5 } else { -1.5 })).collect();
        let high: Vec<f64> = (0..n).map(|j| wave(j, 3.0 + (j % 5) as f64)).collect();
        let low: Vec<f64> = (0..n).map(|j| wave(j, -3.0 - (j % 7) as f64)).collect();
        match k {
            4 => vec![col(open, ChartKind::Stock), col(high, ChartKind::Stock), col(low, ChartKind::Stock), col(close, ChartKind::Stock)],
            3 => vec![col(high, ChartKind::Stock), col(low, ChartKind::Stock), col(close, ChartKind::Stock)],
            _ => vec![col(close, ChartKind::Stock)],
        }
    };
    // Rising and falling stretches, so both colours own pixel columns of their own.
    let steps: Vec<f64> = (0..n).map(|j| if (j / 500) % 2 == 0 { 1.5 } else { -1.0 }).collect();
    let values: Vec<f64> = (0..n).map(|j| wave(j, (j % 11) as f64)).collect();
    let cases = [
        (ChartKind::Stock, data(ohlc(4))),
        (ChartKind::Stock, data(ohlc(3))),
        (ChartKind::Stock, data(ohlc(1))),
        (ChartKind::Waterfall, data(vec![col(steps, ChartKind::Waterfall)])),
        (ChartKind::Pareto, data(vec![col(values, ChartKind::Pareto)])),
        // A funnel narrows stage by stage; a merged row is as wide as its widest bar.
        (ChartKind::Funnel, data(vec![col((0..n).map(|j| (n - j) as f64 + (j % 11) as f64).collect(), ChartKind::Funnel)])),
    ];
    for (kind, d) in &cases {
        let c = plain(*kind);
        let merged = draw(&c, d);
        UNMERGED.with(|u| u.set(true));
        let each = draw(&c, d);
        UNMERGED.with(|u| u.set(false));
        assert!(merged.len() * 4 < each.len(), "{kind:?}: {} shapes merged from {}", merged.len(), each.len());
        let (a, b) = (rasterize(&merged, W, H, [255; 4]), rasterize(&each, W, H, [255; 4]));
        // The same pixels are painted. Their shade differs: the rasteriser samples four lines per
        // pixel, so shapes far thinner than a pixel come out lighter than their real coverage.
        let painted = |p: &[u8]| p.iter().take(3).any(|v| *v < 250);
        let off = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| painted(p) != painted(q)).count();
        assert!(off * 100 <= (W * H) as usize, "{kind:?}: {off} pixels differ");
        if *kind == ChartKind::Waterfall {
            for color in [UP, DOWN] {
                assert!(shows(&a, color, (0.0, 1.0, 0.0, 1.0)), "merged waterfall keeps {color:?} apart");
            }
        }
    }
}

#[test]
fn marks_are_merged_only_closer_than_a_physical_pixel() {
    // A renderer that paints each chart unit as this many pixels (sheet zoom times screen scale).
    struct Scaled(f32);
    impl Measure for Scaled {
        fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
            ApproxMeasure.text_width(text, size, bold)
        }
        fn pixels_per_unit(&self) -> f32 {
            self.0
        }
    }
    let shapes = |n: usize, scale: f32| {
        // Rising throughout: neighbouring bars share a colour and touch, so a column merges them.
        let d = data(vec![series("W", &vec![1.0; n], BLUE, ChartKind::Waterfall)]);
        render(&plain(ChartKind::Waterfall), &d, W as f32, H as f32, &Scaled(scale)).len()
    };
    let unmerged = |n: usize| {
        UNMERGED.with(|u| u.set(true));
        let count = shapes(n, 1.0);
        UNMERGED.with(|u| u.set(false));
        count
    };
    // 1,000 bars are closer than a chart unit, but more than a pixel apart at 4x.
    assert!(shapes(1_000, 1.0) < unmerged(1_000));
    assert_eq!(shapes(1_000, 4.0), unmerged(1_000));
    // 5,000 bars are closer than a pixel even at 4x, in pixel columns a quarter as wide.
    let (coarse, fine) = (shapes(5_000, 1.0), shapes(5_000, 4.0));
    assert!(coarse < fine && fine < unmerged(5_000), "{coarse} shapes at 1x, {fine} at 4x");
}

#[test]
fn merged_bars_leave_data_labels_visible() {
    // 150 labelled bars on a chart narrower than that: several bars share a pixel column, and a
    // shorter bar's label lies inside the run merged up to a taller one.
    let n = 150;
    let falling: Vec<f64> = (0..n).map(|j| 1000.0 * 0.9f64.powi(j as i32)).collect();
    let steps: Vec<f64> = (0..n).map(|j| [100.0, -50.0, 10.0][j % 3]).collect();
    for (kind, vals) in [(ChartKind::Pareto, falling), (ChartKind::Waterfall, steps)] {
        let mut c = plain(kind);
        c.data_labels = true;
        let prims = render(&c, &data(vec![series("S", &vals, BLUE, kind)]), 90.0, H as f32, &ApproxMeasure);
        let bars = prims.iter().filter(|p| matches!(p, Prim::Rect { w, .. } if *w < 5.0)).count();
        assert!(bars < n, "{kind:?}: {bars} bars, so they were not merged");
        for (i, p) in prims.iter().enumerate() {
            let Prim::Text { x: tx, y: ty, .. } = p else { continue };
            let covered =
                prims[i + 1..].iter().any(|q| matches!(q, Prim::Rect { x, y, w, h, .. } if (*x..=x + w).contains(tx) && (*y..=y + h).contains(ty)));
            assert!(!covered, "{kind:?}: a bar drawn later covers the label at {tx}, {ty}");
        }
        // A label is wider than a pixel column, so it can also run under a bar of a later column:
        // every bar of every column comes before the first data label (the axis labels precede the bars).
        let first_bar = prims.iter().position(|p| matches!(p, Prim::Rect { w, .. } if *w < 5.0)).expect("bars");
        let last_bar = prims.iter().rposition(|p| matches!(p, Prim::Rect { w, .. } if *w < 5.0)).expect("bars");
        let labels = prims.iter().enumerate().filter(|(i, p)| *i > first_bar && matches!(p, Prim::Text { .. })).map(|(i, _)| i);
        let (count, before) = labels.fold((0, 0), |(n, b), i| (n + 1, b + usize::from(i < last_bar)));
        assert!(count >= n / 2, "{kind:?}: only {count} data labels");
        assert_eq!(before, 0, "{kind:?}: {before} data labels are drawn before the last bar");
    }
}

#[test]
fn a_pie_legend_measures_only_the_entries_it_can_draw() {
    // One legend entry per slice, 100,000 of them, short enough that none reaches the column cap:
    // only the rows that fit are drawn, so only they are built and measured.
    struct Counting(std::cell::Cell<usize>);
    impl Measure for Counting {
        fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
            self.0.set(self.0.get() + 1);
            ApproxMeasure.text_width(text, size, bold)
        }
    }
    let d = data(vec![series("P", &vec![1.0; 100_000], BLUE, ChartKind::Pie)]);
    for pos in [LegendPos::Right, LegendPos::Left, LegendPos::Bottom, LegendPos::Top] {
        let mut c = plain(ChartKind::Pie);
        c.legend = pos;
        let m = Counting(std::cell::Cell::new(0));
        let prims = render(&c, &d, W as f32, H as f32, &m);
        let entries = prims.iter().filter(|p| matches!(p, Prim::Text { .. })).count();
        assert!(entries > 10, "{pos:?}: {entries} legend entries drawn");
        assert!(m.0.get() < 2_000, "{pos:?}: {} measurements for {entries} drawn entries", m.0.get());
    }
}

#[test]
fn merged_waterfall_columns_keep_overlapping_rising_and_falling_bars_apart() {
    let n = 10_000;
    let cases: [(&str, Vec<f64>); 4] = [
        ("alternating +10/-10", (0..n).map(|j| if j % 2 == 0 { 10.0 } else { -10.0 }).collect()),
        ("alternating -10/+10", (0..n).map(|j| if j % 2 == 0 { -10.0 } else { 10.0 }).collect()),
        ("rising with pullbacks", (0..n).map(|j| if j % 2 == 0 { 3.0 } else { -1.0 }).collect()),
        ("falling with bounces", (0..n).map(|j| if j % 2 == 0 { -3.0 } else { 1.0 }).collect()),
    ];
    let rects_of = |prims: &[Prim], color: Rgba| -> Vec<(usize, f32, f32, f32, f32)> {
        prims
            .iter()
            .enumerate()
            .filter_map(|(idx, p)| match p {
                Prim::Rect { x, y, w, h, fill: Some(f), .. } if *f == color => Some((idx, *x, *y, *w, *h)),
                _ => None,
            })
            .collect()
    };
    let overlaps = |a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)| -> bool {
        let eps = 1e-4;
        a.0 + a.2 > b.0 + eps && b.0 + b.2 > a.0 + eps && a.1 + a.3 > b.1 + eps && b.1 + b.3 > a.1 + eps
    };

    for (name, steps) in &cases {
        let c = plain(ChartKind::Waterfall);
        let d = data(vec![series("W", steps, BLUE, ChartKind::Waterfall)]);
        let merged = draw(&c, &d);
        UNMERGED.with(|u| u.set(true));
        let each = draw(&c, &d);
        UNMERGED.with(|u| u.set(false));

        assert!(merged.len() * 4 < each.len(), "{name}: {} shapes merged from {}", merged.len(), each.len());
        let ups = rects_of(&merged, UP);
        let downs = rects_of(&merged, DOWN);
        let totals = rects_of(&merged, BLUE);
        assert!(ups.len() > 200 && downs.len() > 200, "{name}: {} UP, {} DOWN rects", ups.len(), downs.len());
        assert_eq!(totals.len(), 1, "{name}: expected one Total bar");

        // No UP rectangle may overlap any DOWN rectangle in 2D, and neither may cover Total.
        for &(_, ux, uy, uw, uh) in &ups {
            for &(_, dx, dy, dw, dh) in &downs {
                assert!(!overlaps((ux, uy, uw, uh), (dx, dy, dw, dh)), "{name}: UP ({ux},{uy},{uw},{uh}) overlaps DOWN ({dx},{dy},{dw},{dh})");
            }
            for &(_, tx, ty, tw, th) in &totals {
                assert!(!overlaps((ux, uy, uw, uh), (tx, ty, tw, th)), "{name}: UP overlaps Total");
            }
        }
        for &(_, dx, dy, dw, dh) in &downs {
            for &(_, tx, ty, tw, th) in &totals {
                assert!(!overlaps((dx, dy, dw, dh), (tx, ty, tw, th)), "{name}: DOWN overlaps Total");
            }
        }

        // Across overlapping columns, drawing order follows bar order rather than always painting DOWN last.
        let mut up_after_down = 0usize;
        let mut down_after_up = 0usize;
        let mut col_last: std::collections::BTreeMap<i32, (Option<usize>, Option<usize>)> = std::collections::BTreeMap::new();
        for &(idx, x, _, w, _) in &ups {
            let entry = col_last.entry((x + w * 0.5).floor() as i32).or_default();
            entry.0 = Some(entry.0.map_or(idx, |p| p.max(idx)));
        }
        for &(idx, x, _, w, _) in &downs {
            let entry = col_last.entry((x + w * 0.5).floor() as i32).or_default();
            entry.1 = Some(entry.1.map_or(idx, |p| p.max(idx)));
        }
        for (u, d) in col_last.values() {
            if let (Some(ui), Some(di)) = (u, d) {
                if ui > di {
                    up_after_down += 1;
                } else {
                    down_after_up += 1;
                }
            }
        }
        assert!(up_after_down > 0 && down_after_up > 0, "{name}: up_after_down={up_after_down}, down_after_up={down_after_up}");
    }

    // In a dense alternating series (+10/-10), rasterised pixels inside the bar band keep
    // contribution from UP rather than turning into DOWN-over-white.
    let steps: Vec<f64> = (0..20_000).map(|j| if j % 2 == 0 { 10.0 } else { -10.0 }).collect();
    let c = plain(ChartKind::Waterfall);
    let d = data(vec![series("W", &steps, BLUE, ChartKind::Waterfall)]);
    let merged = draw(&c, &d);
    assert!(merged.len() < 2_000, "20,000 alternating bars merged to {} primitives", merged.len());
    let img = rasterize(&merged, W, H, [255; 4]);
    let mut painted_bar_pixels = 0usize;
    let mut with_up_contribution = 0usize;
    for y in (H as usize / 4)..(3 * H as usize / 4) {
        for x in (W as usize / 4)..(3 * W as usize / 4) {
            let i = (y * W as usize + x) * 4;
            let p = &img[i..i + 4];
            if p[0] < 245 || p[1] < 245 || p[2] < 245 {
                painted_bar_pixels += 1;
                // Any blend of DOWN (R=214) over white (R=255) keeps R >= DOWN[0]; only UP (R=62) pulls red below it.
                if p[0] < DOWN[0] {
                    with_up_contribution += 1;
                }
            }
        }
    }
    assert!(painted_bar_pixels > 1_000, "expected bar pixels in plot interior, got {painted_bar_pixels}");
    assert!(
        with_up_contribution * 2 > painted_bar_pixels,
        "rising colour vanished: only {with_up_contribution}/{painted_bar_pixels} bar pixels had red below DOWN[0]"
    );
}
