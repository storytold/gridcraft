//! Preset pattern fills drawn as vector motifs.
//!
//! A pattern is a small repeating tile of foreground motifs over a background. The 54
//! DrawingML presets are mapped onto a handful of generators (dots, horizontal/vertical/
//! diagonal lines, crosses, grids, checks, bricks, waves, weave and zigzag); each generator
//! supplies a tile size and the motif geometry inside one tile.
//!
//! Motifs are tiled across the shape's bounding box and clipped to the shape itself. Rectangles
//! are used directly; strips and pie/doughnut wedges are split into convex pieces, and each
//! motif is clipped against those pieces with the same Sutherland–Hodgman half-plane clip the
//! gradient bands use. Lines stay [`Prim::Line`], filled motifs become [`Prim::Polygon`]s.

use gridcraft_model::ChartPattern;

use super::fill::clip;
use super::frame::Bx;
use super::{Prim, Rgba};

/// Most motif primitives one pattern fill may emit, keeping dense presets bounded on huge shapes.
const MAX_PATTERN_PRIMS: usize = 4096;
/// Most piece tests one `motifs` call may make: the primitive budget bounds output, not work.
const MAX_PATTERN_TESTS: usize = 4_000_000;
/// Hard bound on visited tiles, even when a thin shape clips every motif away.
const MAX_TILES: usize = 250_000;
const EPS: f32 = 1e-4;

/// A foreground motif in tile coordinates.
#[derive(Clone)]
enum Motif {
    Line { a: [f32; 2], b: [f32; 2], width: f32 },
    Fill(Vec<[f32; 2]>),
}

/// One generator: tile size, tile overshoot of the motifs, and the motifs inside a tile.
struct Spec {
    tw: f32,
    th: f32,
    margin: f32,
    motifs: Vec<Motif>,
}

impl Spec {
    /// The same pattern drawn on `s` times as large a lattice: the motif geometry scales with the
    /// tile, so the foreground keeps the same share of the surface.
    fn scaled(&self, s: f32) -> Spec {
        if (s - 1.0).abs() <= f32::EPSILON {
            return Spec { tw: self.tw, th: self.th, margin: self.margin, motifs: self.motifs.clone() };
        }
        let at = |p: [f32; 2]| [p[0] * s, p[1] * s];
        let motifs = self
            .motifs
            .iter()
            .map(|m| match m {
                Motif::Line { a, b, width } => Motif::Line { a: at(*a), b: at(*b), width: width * s },
                Motif::Fill(pts) => Motif::Fill(pts.iter().copied().map(at).collect()),
            })
            .collect();
        Spec { tw: self.tw * s, th: self.th * s, margin: self.margin * s, motifs }
    }
}

/// Whether the pattern has a known preset and can be drawn.
pub(crate) fn renderable(pattern: &ChartPattern) -> bool {
    pattern.clone().sanitized().is_some()
}

/// The colour the pattern falls back to where it cannot be tiled (merged hairlines): its
/// background. `None` for an unknown preset.
pub(crate) fn mid_color(pattern: &ChartPattern) -> Option<Rgba> {
    pattern.clone().sanitized().map(|p| p.background)
}

/// The pattern's background and motifs inside `rect`, followed by `existing_prims` (a border or
/// label that must stay on top). Unknown presets leave `existing_prims` unchanged.
pub(crate) fn rect_prims(rect: Bx, pattern: &ChartPattern, existing_prims: Vec<Prim>) -> Vec<Prim> {
    let Some(p) = pattern.clone().sanitized() else { return existing_prims };
    if !(rect.w.is_finite() && rect.h.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0 {
        return existing_prims;
    }
    let mut out = vec![Prim::Rect { x: rect.x, y: rect.y, w: rect.w, h: rect.h, fill: Some(p.background), stroke: None, radius: 0.0 }];
    let mut prims = Vec::new();
    motifs(&[rect_points(rect)], &p, &mut prims);
    out.extend(prims);
    out.extend(existing_prims);
    out
}

/// The pattern's background and motifs clipped to the strip between `top` and `base`.
pub(crate) fn area_prims(top: &[[f32; 2]], base: &[[f32; 2]], pattern: &ChartPattern) -> Option<Vec<Prim>> {
    let p = pattern.clone().sanitized()?;
    let n = top.len().min(base.len());
    if n < 2 {
        return None;
    }
    let mut outline: Vec<[f32; 2]> = top[..n].to_vec();
    outline.extend(base[..n].iter().rev().copied());
    if outline.len() < 3 {
        return None;
    }
    // A strip crossing its baseline is a bowtie: triangulating the whole quad paints motifs on
    // the wrong side of the crossing. Split it at the intersection into two convex triangles.
    let mut pieces = Vec::with_capacity((n - 1) * 2);
    let mut crosses = false;
    for i in 0..n - 1 {
        if let Some(x) = segment_cross(top[i], top[i + 1], base[i], base[i + 1]) {
            crosses = true;
            triangle(&mut pieces, top[i], x, base[i]);
            triangle(&mut pieces, top[i + 1], x, base[i + 1]);
        } else {
            triangle(&mut pieces, top[i], top[i + 1], base[i + 1]);
            triangle(&mut pieces, top[i], base[i + 1], base[i]);
        }
    }
    if pieces.is_empty() {
        return None;
    }
    // A non-crossing strip is a simple polygon, so keep its background as one layer (translucent
    // fills must not double-blend along split diagonals). A strip that crosses its baseline is a
    // bow-tie: its background uses the same convex split pieces as the motifs.
    let mut out: Vec<Prim> = if crosses {
        pieces.iter().map(|pts| Prim::Polygon { pts: pts.clone(), fill: p.background, stroke: None }).collect()
    } else {
        vec![Prim::Polygon { pts: outline, fill: p.background, stroke: None }]
    };
    motifs(&pieces, &p, &mut out);
    Some(out)
}

/// The pattern's background and motifs clipped to the annular sector of `r_inner..r_outer`
/// around `(cx, cy)`, spanning `a0..a0 + sweep` (radians, 0 at 12 o'clock, clockwise).
pub(crate) fn wedge_prims(cx: f32, cy: f32, r_outer: f32, r_inner: f32, a0: f32, sweep: f32, pattern: &ChartPattern) -> Option<Vec<Prim>> {
    let p = pattern.clone().sanitized()?;
    if !(cx.is_finite() && cy.is_finite() && r_outer.is_finite() && r_inner.is_finite()) || r_outer <= 0.0 || sweep.abs() <= EPS {
        return None;
    }
    let inner = r_inner.max(0.0).min(r_outer);
    let steps = ((r_outer * sweep.abs() / 2.0).ceil() as usize).clamp(4, 128);
    let at = |r: f32, a: f32| [cx + r * a.sin(), cy - r * a.cos()];
    let mut pieces = Vec::with_capacity(steps);
    for k in 0..steps {
        let a = a0 + sweep * k as f32 / steps as f32;
        let b = a0 + sweep * (k + 1) as f32 / steps as f32;
        if inner > 0.0 {
            pieces.push(vec![at(r_outer, a), at(r_outer, b), at(inner, b), at(inner, a)]);
        } else {
            pieces.push(vec![[cx, cy], at(r_outer, a), at(r_outer, b)]);
        }
    }
    // The background uses the same convex radial pieces as the motifs: a single annular-sector
    // polygon is concave and the screen painter's area mesh would bridge across the slice.
    let mut out: Vec<Prim> = pieces.iter().map(|pts| Prim::Polygon { pts: pts.clone(), fill: p.background, stroke: None }).collect();
    motifs(&pieces, &p, &mut out);
    Some(out)
}

fn triangle(pieces: &mut Vec<Vec<[f32; 2]>>, a: [f32; 2], b: [f32; 2], c: [f32; 2]) {
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() > EPS && [a, b, c].iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        pieces.push(vec![a, b, c]);
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Bounds {
    fn union(self, other: Self) -> Self {
        Self { x0: self.x0.min(other.x0), y0: self.y0.min(other.y0), x1: self.x1.max(other.x1), y1: self.y1.max(other.y1) }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x0 <= other.x1 + EPS && other.x0 <= self.x1 + EPS && self.y0 <= other.y1 + EPS && other.y0 <= self.y1 + EPS
    }
}

fn bounds(pts: &[[f32; 2]]) -> Option<Bounds> {
    let mut b = Bounds { x0: f32::INFINITY, y0: f32::INFINITY, x1: f32::NEG_INFINITY, y1: f32::NEG_INFINITY };
    for p in pts {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return None;
        }
        b.x0 = b.x0.min(p[0]);
        b.y0 = b.y0.min(p[1]);
        b.x1 = b.x1.max(p[0]);
        b.y1 = b.y1.max(p[1]);
    }
    (b.x0 <= b.x1 && b.y0 <= b.y1).then_some(b)
}

fn rect_points(rect: Bx) -> Vec<[f32; 2]> {
    vec![[rect.x, rect.y], [rect.x + rect.w, rect.y], [rect.x + rect.w, rect.y + rect.h], [rect.x, rect.y + rect.h]]
}

fn rect_motif(x: f32, y: f32, w: f32, h: f32) -> Motif {
    Motif::Fill(vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
}

fn line_motif(a: [f32; 2], b: [f32; 2], width: f32) -> Motif {
    Motif::Line { a, b, width }
}

fn segments(pts: &[[f32; 2]], width: f32) -> Vec<Motif> {
    pts.windows(2).map(|w| line_motif(w[0], w[1], width)).collect()
}

fn circle_motif(cx: f32, cy: f32, r: f32, width: f32, steps: usize) -> Vec<Motif> {
    let mut pts = Vec::with_capacity(steps + 1);
    for k in 0..=steps {
        let a = k as f32 * std::f32::consts::TAU / steps as f32;
        pts.push([cx + r * a.cos(), cy + r * a.sin()]);
    }
    segments(&pts, width)
}

/// A regular octagon with circumradius `r` around `(cx, cy)`.
fn octagon(cx: f32, cy: f32, r: f32) -> Vec<[f32; 2]> {
    let mut pts = Vec::with_capacity(8);
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        pts.push([cx + r * a.cos(), cy + r * a.sin()]);
    }
    pts
}

fn dot_motif(cx: f32, cy: f32, r: f32) -> Motif {
    Motif::Fill(octagon(cx, cy, r))
}

/// The foreground ring of a dense preset: eight convex quads between the octagonal hole and the
/// tile edges. The hole is left unpainted, so a transparent background stays transparent.
fn ring_motifs(cx: f32, cy: f32, r: f32, half: f32) -> Vec<Motif> {
    let hole = octagon(cx, cy, r);
    (0..8)
        .map(|k| {
            let a = hole[k];
            let b = hole[(k + 1) % 8];
            let outer = |p: [f32; 2]| {
                let d = [p[0] - cx, p[1] - cy];
                let s = half / d[0].abs().max(d[1].abs());
                [cx + d[0] * s, cy + d[1] * s]
            };
            Motif::Fill(vec![a, b, outer(b), outer(a)])
        })
        .collect()
}

/// A dot lattice whose foreground covers about `percent` of the surface, as DrawingML defines the
/// `pct*` presets. Up to 50% a single dot per tile reaches the target; denser presets paint the
/// tile and punch a background hole, because dots that large would merge into a solid field.
fn dots(tile: f32, percent: f32) -> Spec {
    const OCTAGON: f32 = 2.828_427; // area of a unit-circumradius regular octagon
    if percent <= 50.0 {
        let r = ((percent / 100.0 * tile * tile) / OCTAGON).sqrt().min(tile * 0.5);
        Spec { tw: tile, th: tile, margin: r + 1.0, motifs: vec![dot_motif(tile / 2.0, tile / 2.0, r)] }
    } else {
        let hole = (((100.0 - percent) / 100.0 * tile * tile) / OCTAGON).sqrt();
        Spec { tw: tile, th: tile, margin: 1.0, motifs: ring_motifs(tile / 2.0, tile / 2.0, hole, tile / 2.0) }
    }
}

fn hlines(tile: f32, width: f32, dash: bool) -> Spec {
    let end = if dash { tile * 0.55 } else { tile };
    Spec { tw: tile, th: tile, margin: width + 2.0, motifs: vec![line_motif([0.0, tile / 2.0], [end, tile / 2.0], width)] }
}

fn vlines(tile: f32, width: f32, dash: bool) -> Spec {
    let end = if dash { tile * 0.55 } else { tile };
    Spec { tw: tile, th: tile, margin: width + 2.0, motifs: vec![line_motif([tile / 2.0, 0.0], [tile / 2.0, end], width)] }
}

fn crosses(tile: f32, width: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: width + 2.0,
        motifs: vec![line_motif([0.0, tile / 2.0], [tile, tile / 2.0], width), line_motif([tile / 2.0, 0.0], [tile / 2.0, tile], width)],
    }
}

fn diagonal(tile: f32, width: f32, down: bool, dash: bool) -> Spec {
    let (a, b) = if down { ([0.0, 0.0], [tile, tile]) } else { ([0.0, tile], [tile, 0.0]) };
    let b = if dash { [a[0] + (b[0] - a[0]) * 0.55, a[1] + (b[1] - a[1]) * 0.55] } else { b };
    Spec { tw: tile, th: tile, margin: tile + width, motifs: vec![line_motif(a, b, width)] }
}

fn diagonal_cross(tile: f32, width: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: tile + width,
        motifs: vec![line_motif([0.0, 0.0], [tile, tile], width), line_motif([0.0, tile], [tile, 0.0], width)],
    }
}

fn checks(tile: f32) -> Spec {
    let cell = tile / 2.0;
    Spec { tw: tile, th: tile, margin: 1.0, motifs: vec![rect_motif(0.0, 0.0, cell, cell), rect_motif(cell, cell, cell, cell)] }
}

fn grid(tile: f32, width: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: width + 2.0,
        motifs: vec![line_motif([0.0, tile / 2.0], [tile, tile / 2.0], width), line_motif([tile / 2.0, 0.0], [tile / 2.0, tile], width)],
    }
}

fn dot_grid(tile: f32, width: f32, r: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: width + 2.0,
        motifs: vec![
            line_motif([0.0, tile / 2.0], [tile, tile / 2.0], width),
            line_motif([tile / 2.0, 0.0], [tile / 2.0, tile], width),
            dot_motif(tile / 2.0, tile / 2.0, r),
        ],
    }
}

fn confetti(tile: f32, dots: &[(f32, f32, f32)]) -> Spec {
    Spec { tw: tile, th: tile, margin: 4.0, motifs: dots.iter().map(|(x, y, r)| dot_motif(*x, *y, *r)).collect() }
}

fn bricks(tw: f32, th: f32) -> Spec {
    Spec {
        tw,
        th,
        margin: 2.0,
        motifs: vec![
            line_motif([0.0, 0.0], [tw, 0.0], 1.0),
            line_motif([0.0, 0.0], [0.0, th / 2.0], 1.0),
            line_motif([tw / 2.0, th / 2.0], [tw / 2.0, th], 1.0),
        ],
    }
}

fn diamond(tile: f32, solid: bool, dot: bool) -> Spec {
    let (c, r) = (tile / 2.0, tile / 2.0);
    let pts = [[c, c - r], [c + r, c], [c, c + r], [c - r, c]];
    let mut motifs = if solid {
        vec![Motif::Fill(pts.to_vec())]
    } else {
        let mut closed = pts.to_vec();
        closed.push(pts[0]);
        segments(&closed, 1.0)
    };
    if dot {
        motifs.push(dot_motif(c, c, r * 0.3));
    }
    Spec { tw: tile, th: tile, margin: tile / 2.0 + 1.0, motifs }
}

fn plaid(tile: f32, width: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: width + 2.0,
        motifs: vec![
            line_motif([0.0, tile * 0.25], [tile, tile * 0.25], width),
            line_motif([0.0, tile * 0.75], [tile, tile * 0.75], width),
            line_motif([tile * 0.25, 0.0], [tile * 0.25, tile], width),
            line_motif([tile * 0.75, 0.0], [tile * 0.75, tile], width),
        ],
    }
}

fn sphere(tile: f32) -> Spec {
    let mut motifs = circle_motif(tile / 2.0, tile / 2.0, tile * 0.2, 1.0, 12);
    motifs.extend(circle_motif(tile / 2.0, tile / 2.0, tile * 0.42, 1.0, 16));
    Spec { tw: tile, th: tile, margin: tile / 2.0 + 2.0, motifs }
}

fn weave(tile: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: 2.0,
        motifs: vec![
            line_motif([0.0, tile * 0.25], [tile / 2.0, tile * 0.25], 1.8),
            line_motif([tile * 0.75, 0.0], [tile * 0.75, tile / 2.0], 1.8),
            line_motif([tile / 2.0, tile * 0.75], [tile, tile * 0.75], 1.8),
            line_motif([tile * 0.25, tile / 2.0], [tile * 0.25, tile], 1.8),
        ],
    }
}

fn divot(tile: f32) -> Spec {
    Spec {
        tw: tile,
        th: tile,
        margin: 3.0,
        motifs: vec![dot_motif(tile / 2.0, tile / 2.0, 0.9), line_motif([tile / 2.0, tile / 2.0], [tile / 2.0, tile * 0.85], 0.7)],
    }
}

fn shingle(tw: f32, th: f32) -> Spec {
    Spec {
        tw,
        th,
        margin: 2.0,
        motifs: vec![
            line_motif([0.0, 0.0], [tw, 0.0], 1.0),
            line_motif([0.0, 0.0], [0.0, th / 2.0], 1.0),
            line_motif([tw / 2.0, th / 2.0], [tw / 2.0, th], 1.0),
        ],
    }
}

fn zigzag(tw: f32, th: f32) -> Spec {
    let pts = [[0.0, th * 0.75], [tw * 0.25, th * 0.25], [tw * 0.5, th * 0.75], [tw * 0.75, th * 0.25], [tw, th * 0.75]];
    Spec { tw, th, margin: th, motifs: segments(&pts, 1.0) }
}

/// The generator for a preset: the table shared by several presets, and their tile parameters.
fn spec(preset: &str) -> Spec {
    match preset {
        "pct5" => dots(16.0, 5.0),
        "pct10" => dots(14.0, 10.0),
        "pct20" => dots(12.0, 20.0),
        "pct25" => dots(11.0, 25.0),
        "pct30" => dots(10.0, 30.0),
        "pct40" => dots(9.0, 40.0),
        "pct50" => dots(8.0, 50.0),
        "pct60" => dots(7.0, 60.0),
        "pct70" => dots(6.0, 70.0),
        "pct75" => dots(5.5, 75.0),
        "pct80" => dots(5.0, 80.0),
        "pct90" => dots(4.5, 90.0),
        "horz" | "ltHorz" | "dkHorz" | "narHorz" | "dashHorz" => match preset {
            "ltHorz" => hlines(6.0, 0.6, false),
            "dkHorz" => hlines(6.0, 2.2, false),
            "narHorz" => hlines(3.0, 0.8, false),
            "dashHorz" => hlines(8.0, 1.2, true),
            _ => hlines(6.0, 1.2, false),
        },
        "vert" | "ltVert" | "dkVert" | "narVert" | "dashVert" => match preset {
            "ltVert" => vlines(6.0, 0.6, false),
            "dkVert" => vlines(6.0, 2.2, false),
            "narVert" => vlines(3.0, 0.8, false),
            "dashVert" => vlines(8.0, 1.2, true),
            _ => vlines(6.0, 1.2, false),
        },
        "cross" => crosses(6.0, 1.1),
        "dnDiag" | "ltDnDiag" | "dkDnDiag" | "wdDnDiag" | "dashDnDiag" => match preset {
            "ltDnDiag" => diagonal(8.0, 0.6, true, false),
            "dkDnDiag" => diagonal(8.0, 2.2, true, false),
            "wdDnDiag" => diagonal(16.0, 1.2, true, false),
            "dashDnDiag" => diagonal(10.0, 1.2, true, true),
            _ => diagonal(8.0, 1.2, true, false),
        },
        "upDiag" | "ltUpDiag" | "dkUpDiag" | "wdUpDiag" | "dashUpDiag" => match preset {
            "ltUpDiag" => diagonal(8.0, 0.6, false, false),
            "dkUpDiag" => diagonal(8.0, 2.2, false, false),
            "wdUpDiag" => diagonal(16.0, 1.2, false, false),
            "dashUpDiag" => diagonal(10.0, 1.2, false, true),
            _ => diagonal(8.0, 1.2, false, false),
        },
        "diagCross" => diagonal_cross(8.0, 1.1),
        "smCheck" => checks(4.0),
        "lgCheck" => checks(8.0),
        "smGrid" => grid(3.0, 0.5),
        "lgGrid" => grid(10.0, 0.9),
        "dotGrid" => dot_grid(8.0, 0.5, 0.8),
        "smConfetti" => confetti(10.0, &[(2.0, 3.0, 0.8), (7.0, 7.0, 0.6)]),
        "lgConfetti" => confetti(14.0, &[(2.5, 3.0, 1.2), (8.0, 8.0, 1.0), (11.0, 3.5, 0.8)]),
        "horzBrick" => bricks(12.0, 8.0),
        "diagBrick" => {
            let mut spec = bricks(12.0, 8.0);
            spec.motifs.push(line_motif([0.0, 0.0], [6.0, 4.0], 0.9));
            spec
        }
        "solidDmnd" => diamond(8.0, true, false),
        "openDmnd" => diamond(10.0, false, false),
        "dotDmnd" => diamond(10.0, false, true),
        "plaid" => plaid(8.0, 2.0),
        "sphere" => sphere(10.0),
        "weave" => weave(8.0),
        "divot" => divot(6.0),
        "shingle" => shingle(10.0, 6.0),
        "wave" => {
            let pts = [[0.0, 4.0], [2.5, 1.0], [5.0, 4.0], [7.5, 7.0], [10.0, 4.0]];
            Spec { tw: 10.0, th: 8.0, margin: 6.0, motifs: segments(&pts, 1.0) }
        }
        "trellis" => diagonal_cross(8.0, 0.7),
        "zigZag" => zigzag(10.0, 8.0),
        // Only known presets reach here (`sanitized` filters them).
        _ => dots(8.0, 10.0),
    }
}

/// Tiles the pattern's motifs over `pieces`' bounding box, clipping each to the convex pieces.
/// The primitive budget counts emitted prims only; a surface whose motifs would not fit is
/// reduced to its uniform background rather than being drawn row by row down to the limit, and the
/// number of piece tests is bounded separately so empty tiles cannot make the scan unbounded.
fn motifs(pieces: &[Vec<[f32; 2]>], pattern: &ChartPattern, out: &mut Vec<Prim>) {
    let Some(piece_bounds) = pieces.iter().map(|p| bounds(p)).collect::<Option<Vec<_>>>() else {
        return;
    };
    if piece_bounds.is_empty() {
        return;
    }
    let spec = spec(&pattern.preset);
    if !(spec.tw.is_finite() && spec.th.is_finite() && spec.tw >= 0.5 && spec.th >= 0.5) {
        return;
    }
    let mut all = piece_bounds[0];
    for b in &piece_bounds[1..] {
        all = all.union(*b);
    }
    let end_x = all.x1 + spec.margin;
    let end_y = all.y1 + spec.margin;
    // A dense surface is redrawn on a progressively coarser lattice until its motifs fit the
    // primitive budget, so the pattern always covers the whole shape instead of stopping part way
    // down; only a surface that no lattice can paint within the test budget is left as its
    // uniform background.
    let before = out.len();
    let mut scale = 1.0f32;
    let mut total = 0usize;
    loop {
        let mut tests = 0usize;
        let spec = spec.scaled(scale);
        let start_x = ((all.x0 - spec.margin) / spec.tw).floor() * spec.tw;
        let start_y = ((all.y0 - spec.margin) / spec.th).floor() * spec.th;
        let nx = (((end_x - start_x) / spec.tw).ceil() as usize).max(1);
        let ny = (((end_y - start_y) / spec.th).ceil() as usize).max(1);
        if nx.saturating_mul(ny) > MAX_TILES {
            // Try the next coarser lattice instead of giving up on the first one: a small tile
            // must still cover the shape, just with fewer, larger motifs.
            out.truncate(before);
            if scale >= 128.0 {
                return;
            }
            scale *= 2.0;
            continue;
        }
        out.truncate(before);
        if tile_motifs(pieces, &piece_bounds, &spec, pattern, start_x, start_y, end_x, end_y, nx, ny, out, &mut tests) {
            return;
        }
        total += tests;
        if total > 4 * MAX_PATTERN_TESTS || scale >= 128.0 {
            out.truncate(before);
            return;
        }
        scale *= 2.0;
    }
}

/// One tiling pass. Returns false when either budget is exhausted, leaving the caller to drop the
/// partial motifs and fall back to the uniform background.
#[allow(clippy::too_many_arguments)]
fn tile_motifs(
    pieces: &[Vec<[f32; 2]>],
    piece_bounds: &[Bounds],
    spec: &Spec,
    pattern: &ChartPattern,
    start_x: f32,
    start_y: f32,
    end_x: f32,
    end_y: f32,
    nx: usize,
    ny: usize,
    out: &mut Vec<Prim>,
    tests: &mut usize,
) -> bool {
    let base = out.len();
    for iy in 0..ny {
        let ty = start_y + iy as f32 * spec.th;
        if ty > end_y {
            break;
        }
        for ix in 0..nx {
            let tx = start_x + ix as f32 * spec.tw;
            if tx > end_x {
                break;
            }
            for motif in &spec.motifs {
                match motif {
                    Motif::Line { a, b, width } => {
                        let (a, b) = translate_line(*a, *b, tx, ty);
                        let Some(mb) = line_bbox(a, b, *width) else { continue };
                        // The rasteriser expands a line to its full stroke width. Clip that
                        // expanded quad, not just its centreline, or a hatch near a sloped edge
                        // paints into the neighbouring plot. Lines away from the edge stay lines.
                        let stroke = stroke_quad(a, b, *width);
                        for (piece, pb) in pieces.iter().zip(piece_bounds) {
                            *tests += 1;
                            if *tests > MAX_PATTERN_TESTS {
                                return false;
                            }
                            if !mb.overlaps(*pb) {
                                continue;
                            }
                            let clipped_stroke = stroke.as_ref().map(|quad| clip_to(piece, quad));
                            let bleeds = match (&stroke, &clipped_stroke) {
                                (Some(quad), Some(clipped)) => poly_area(clipped).abs() < poly_area(quad).abs() - EPS,
                                _ => false,
                            };
                            if bleeds {
                                // The stroke crosses this piece's edge. Emit its clipped part even
                                // when the centreline only touches the piece at one point: the
                                // neighbouring piece clips the other side, so gating on the
                                // centreline would leave a gap along the shared edge.
                                if let Some(pts) = clipped_stroke
                                    && pts.len() >= 3
                                    && poly_area(&pts).abs() > EPS
                                {
                                    out.push(Prim::Polygon { pts, fill: pattern.foreground, stroke: None });
                                    if out.len() - base >= MAX_PATTERN_PRIMS {
                                        return false;
                                    }
                                }
                            } else if let Some((p0, p1)) = clip_segment(a, b, piece)
                                && distance(p0, p1) > EPS
                            {
                                // Wholly inside the piece: the centreline is the stroke.
                                out.push(Prim::Line { pts: vec![p0, p1], color: pattern.foreground, width: *width, dash: false });
                                if out.len() - base >= MAX_PATTERN_PRIMS {
                                    return false;
                                }
                            }
                        }
                    }
                    Motif::Fill(tile) => {
                        let pts: Vec<[f32; 2]> = tile.iter().map(|p| translate(*p, tx, ty)).collect();
                        let Some(mb) = bounds(&pts) else { continue };
                        for (piece, pb) in pieces.iter().zip(piece_bounds) {
                            *tests += 1;
                            if *tests > MAX_PATTERN_TESTS {
                                return false;
                            }
                            if !mb.overlaps(*pb) {
                                continue;
                            }
                            let clipped = clip_to(piece, &pts);
                            if clipped.len() >= 3 {
                                out.push(Prim::Polygon { pts: clipped, fill: pattern.foreground, stroke: None });
                                if out.len() - base >= MAX_PATTERN_PRIMS {
                                    return false;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    true
}

fn poly_area(pts: &[[f32; 2]]) -> f32 {
    (0..pts.len())
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f32>()
        / 2.0
}

/// The rectangle a line becomes once the rasteriser expands it to its stroke width.
fn stroke_quad(a: [f32; 2], b: [f32; 2], width: f32) -> Option<Vec<[f32; 2]>> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if !len.is_finite() || len <= EPS {
        return None;
    }
    let n = [-d[1] / len * width / 2.0, d[0] / len * width / 2.0];
    Some(vec![[a[0] + n[0], a[1] + n[1]], [b[0] + n[0], b[1] + n[1]], [b[0] - n[0], b[1] - n[1]], [a[0] - n[0], a[1] - n[1]]])
}

/// The proper crossing of two segments, where a rising area edge meets a falling baseline.
fn segment_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> Option<[f32; 2]> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() <= EPS {
        return None;
    }
    let q = [c[0] - a[0], c[1] - a[1]];
    let t = (q[0] * s[1] - q[1] * s[0]) / den;
    let u = (q[0] * r[1] - q[1] * r[0]) / den;
    (t > EPS && t < 1.0 - EPS && u > EPS && u < 1.0 - EPS).then(|| [a[0] + t * r[0], a[1] + t * r[1]])
}

fn translate(p: [f32; 2], tx: f32, ty: f32) -> [f32; 2] {
    [p[0] + tx, p[1] + ty]
}

fn translate_line(a: [f32; 2], b: [f32; 2], tx: f32, ty: f32) -> ([f32; 2], [f32; 2]) {
    (translate(a, tx, ty), translate(b, tx, ty))
}

fn line_bbox(a: [f32; 2], b: [f32; 2], width: f32) -> Option<Bounds> {
    if !(a[0].is_finite() && a[1].is_finite() && b[0].is_finite() && b[1].is_finite()) {
        return None;
    }
    let h = width / 2.0 + EPS;
    Some(Bounds { x0: a[0].min(b[0]) - h, y0: a[1].min(b[1]) - h, x1: a[0].max(b[0]) + h, y1: a[1].max(b[1]) + h })
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

/// Sutherland–Hodgman clip of the convex `subject` by the convex polygon `clip_poly`.
fn clip_to(clip_poly: &[[f32; 2]], subject: &[[f32; 2]]) -> Vec<[f32; 2]> {
    if clip_poly.len() < 3 || subject.len() < 3 {
        return Vec::new();
    }
    let area: f32 = (0..clip_poly.len())
        .map(|i| {
            let a = clip_poly[i];
            let b = clip_poly[(i + 1) % clip_poly.len()];
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    let ccw = area >= 0.0;
    let mut poly = subject.to_vec();
    for i in 0..clip_poly.len() {
        if poly.len() < 3 {
            return Vec::new();
        }
        let p0 = clip_poly[i];
        let p1 = clip_poly[(i + 1) % clip_poly.len()];
        let e = [p1[0] - p0[0], p1[1] - p0[1]];
        let n = if ccw { [-e[1], e[0]] } else { [e[1], -e[0]] };
        let c = n[0] * p0[0] + n[1] * p0[1];
        poly = clip(&poly, n, c, true);
    }
    poly
}

/// Cyrus–Beck clip of segment `a..b` against the convex polygon `poly`.
fn clip_segment(a: [f32; 2], b: [f32; 2], poly: &[[f32; 2]]) -> Option<([f32; 2], [f32; 2])> {
    if poly.len() < 3 {
        return None;
    }
    let area: f32 = (0..poly.len())
        .map(|i| {
            let p = poly[i];
            let q = poly[(i + 1) % poly.len()];
            p[0] * q[1] - q[0] * p[1]
        })
        .sum();
    let ccw = area >= 0.0;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for i in 0..poly.len() {
        let p0 = poly[i];
        let p1 = poly[(i + 1) % poly.len()];
        let e = [p1[0] - p0[0], p1[1] - p0[1]];
        let n = if ccw { [-e[1], e[0]] } else { [e[1], -e[0]] };
        let fa = (a[0] - p0[0]) * n[0] + (a[1] - p0[1]) * n[1];
        let fb = (b[0] - p0[0]) * n[0] + (b[1] - p0[1]) * n[1];
        if fa < -EPS && fb < -EPS {
            return None;
        }
        let denom = fa - fb;
        if denom.abs() > f32::EPSILON {
            let t = fa / denom;
            if fa < 0.0 {
                t0 = t0.max(t);
            } else if fb < 0.0 {
                t1 = t1.min(t);
            }
        }
        if t0 > t1 {
            return None;
        }
    }
    let at = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    Some((at(t0), at(t1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pat(preset: &str, background: Rgba) -> ChartPattern {
        ChartPattern { preset: preset.into(), foreground: [255, 0, 0, 255], background }
    }

    #[test]
    fn a_hatch_near_a_sloped_edge_is_clipped_at_full_stroke_width() {
        let piece = vec![[0.0, 0.0], [100.0, 0.0], [0.0, 100.0]];
        let spec = Spec { tw: 100.0, th: 100.0, margin: 0.0, motifs: vec![line_motif([0.0, 100.0], [100.0, 0.0], 8.0)] };
        let pb = bounds(&piece).expect("piece bounds");
        let mut out = Vec::new();
        let mut tests = 0;
        assert!(tile_motifs(
            std::slice::from_ref(&piece),
            &[pb],
            &spec,
            &pat("horz", [0, 0, 0, 0]),
            0.0,
            0.0,
            100.0,
            100.0,
            1,
            1,
            &mut out,
            &mut tests
        ));
        assert!(!out.is_empty(), "the hatch is drawn");
        for prim in &out {
            let quad = match prim {
                Prim::Line { pts, width, .. } => stroke_quad(pts[0], pts[1], *width),
                Prim::Polygon { pts, .. } => Some(pts.clone()),
                other => panic!("unexpected hatch primitive: {other:?}"),
            };
            let Some(quad) = quad else { continue };
            let clipped = clip_to(&piece, &quad);
            assert!((poly_area(&clipped) - poly_area(&quad)).abs() < EPS, "no stroke escapes the area: {prim:?}");
        }
    }

    fn covers(prims: &[Prim], foreground: Rgba, p: [f32; 2]) -> bool {
        prims.iter().any(|prim| match prim {
            Prim::Polygon { pts, fill, .. } if *fill == foreground => {
                let mut inside = false;
                let mut j = pts.len().wrapping_sub(1);
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[j]);
                    if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
                        inside = !inside;
                    }
                    j = i;
                }
                inside
            }
            Prim::Line { pts, width, color, .. } if *color == foreground => {
                let (a, b) = (pts[0], pts[1]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-9)).clamp(0.0, 1.0);
                let d = [p[0] - (a[0] + ab[0] * t), p[1] - (a[1] + ab[1] * t)];
                (d[0] * d[0] + d[1] * d[1]).sqrt() <= *width / 2.0 + 1e-3
            }
            _ => false,
        })
    }

    #[test]
    fn a_hatch_stroke_crossing_the_internal_diagonal_leaves_no_gap() {
        let pattern = pat("horz", [200, 210, 220, 255]);
        let prims = area_prims(&[[0.0, 0.0], [12.0, 0.0]], &[[0.0, 6.0], [12.0, 6.0]], &pattern).expect("strip");
        // The strip is two triangles meeting along (0,0)-(12,6). The `horz` stroke at y = 3 meets
        // that diagonal at (6,3): its centreline only touches the upper triangle, while its band
        // crosses it, so the upper triangle must still paint its clipped half of the stroke.
        let foreground = pattern.foreground;
        assert!(covers(&prims, foreground, [5.9, 2.8]), "the stroke crosses the diagonal without a gap: {prims:?}");
        assert!(covers(&prims, foreground, [6.1, 2.8]), "and reaches the far side of the diagonal");
        assert!(covers(&prims, foreground, [5.9, 3.2]), "the lower half of the stroke is painted");
        assert!(covers(&prims, foreground, [6.1, 3.2]));
    }

    #[test]
    fn an_area_strip_that_crosses_its_baseline_does_not_paint_the_bowtie() {
        let prims =
            area_prims(&[[0.0, 0.0], [10.0, 10.0]], &[[0.0, 10.0], [10.0, 0.0]], &pat("pct90", [200, 210, 220, 255])).expect("crossing strip");
        let painted: f32 = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Polygon { pts, fill, .. } if *fill == [255, 0, 0, 255] => Some(poly_area(pts).abs()),
                _ => None,
            })
            .sum();
        assert!(painted <= 50.0 + 1e-3, "motifs stay inside the 50-unit strip, not the 100-unit bowtie: {painted}");
        let background: f32 = prims
            .iter()
            .filter_map(|p| match p {
                Prim::Polygon { pts, fill, .. } if *fill == [200, 210, 220, 255] => Some(poly_area(pts).abs()),
                _ => None,
            })
            .sum();
        assert!(background <= 50.0 + 1e-3, "background stays inside the strip, not the bowtie: {background}");
    }

    #[test]
    fn a_translucent_area_background_stays_one_layer() {
        let pattern = ChartPattern { preset: "pct5".into(), foreground: [0, 0, 0, 0], background: [200, 210, 220, 128] };
        let prims = area_prims(&[[0.0, 0.0], [4.0, 0.0]], &[[0.0, 4.0], [4.0, 4.0]], &pattern).expect("strip");
        let pixels = crate::raster::rasterize(&prims, 4, 4, [0, 0, 0, 0]);
        let alphas: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|px| px[3]).collect();
        assert!(alphas.iter().all(|&a| a == 128), "translucent background composites once: {alphas:?}");
    }

    #[test]
    fn a_dense_percent_pattern_leaves_its_holes_transparent() {
        let pattern = pat("pct90", [0, 0, 0, 0]);
        let prims = rect_prims(Bx { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, &pattern, Vec::new());
        let pixels = crate::raster::rasterize(&prims, 100, 100, [0, 0, 0, 0]);
        let painted = pixels.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
        assert!((8_500..=9_500).contains(&painted), "pct90 paints about 90% with real holes: {painted}");
    }

    /// Adjacent ring quads and neighbouring tiles share edges that run through pixel centres
    /// (`x = 4.5, 9.5, …`). The rasteriser must union their coverage; blending each partial
    /// coverage separately left a 25%-transparent seam over the background.
    ///
    /// The surface is small enough that the pattern keeps its 4.5 px lattice: at 100×100 the
    /// primitive budget doubles the tile to 9 px, whose holes fall on the sampled columns.
    #[test]
    fn a_dense_percent_pattern_has_no_seam_at_shared_edges() {
        let pattern = pat("pct90", [0, 0, 0, 0]);
        let prims = rect_prims(Bx { x: 0.0, y: 0.0, w: 30.0, h: 30.0 }, &pattern, Vec::new());
        let pixels = crate::raster::rasterize(&prims, 30, 30, [0, 0, 0, 0]);
        let mut seams = 0;
        for x in [4usize, 13, 22] {
            for y in 0..30 {
                let alpha = pixels[(y * 30 + x) * 4 + 3];
                if alpha < 255 {
                    seams += 1;
                }
            }
        }
        assert_eq!(seams, 0, "shared tile edges stay fully opaque, not 75% over the background");
    }
}
