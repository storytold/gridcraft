use super::draw::{Block, PdfMeasure, Xf, draw_prims, rgb_of};
use super::text::wrap_lines;
use super::{Affine, Anchor, CellRef, Font, Page, Point, RangeRef, Rect, ShapeKind, Sheet, TextDirection, Value, Workbook};
use std::borrow::Cow;
use std::collections::hash_map::Entry;

/// A decoded picture: RGBA pixels, width, height.
type Decoded = (Vec<u8>, u32, u32);

/// Most bytes of decoded pictures one render memoizes; a picture decoded past it is used once
/// and dropped (and decoded again on the next page that prints it).
const MAX_PIC_CACHE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PicKey {
    /// A floating picture: sheet index and position in `Sheet::images`.
    Floating(usize, usize),
    /// A cell picture: sheet index, cell and the thumbnail size it is decoded at.
    Cell(usize, CellRef, u32, u32),
}

/// Decoded pictures reused across the pages (and repeated title rows) that print them, so a
/// picture is decoded once per render instead of once per page (#2389).
#[derive(Default)]
pub(super) struct PicCache {
    map: std::collections::HashMap<PicKey, Option<Decoded>>,
    /// Bytes of pixels in `map`.
    bytes: u64,
    /// Laid-out charts (with their [`chart_cost`](super::chart_cost)) keyed by (sheet, chart),
    /// rendered once however many pages they touch. Only charts that can still be drawn are kept.
    pub(super) charts: std::collections::HashMap<(usize, usize), (Vec<gridcraft_chart::Prim>, usize)>,
    /// Charts too big for what was left of the budget: never drawn, so not rendered again.
    pub(super) rejected_charts: std::collections::HashSet<(usize, usize)>,
    /// Chart cost units emitted so far. Each page a chart touches gets its own copy in the PDF,
    /// so a workbook-controlled anchor over thousands of pages would multiply them without bound.
    pub(super) chart_prims: usize,
}

impl PicCache {
    /// The decoded picture for `key`, running `decode` the first time. A failed decode is
    /// remembered too; a decode that does not fit in the cache is returned without being kept.
    fn get(&mut self, key: PicKey, decode: impl FnOnce() -> Option<Decoded>) -> Option<Cow<'_, Decoded>> {
        let slot = match self.map.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let decoded = decode();
                let size = decoded.as_ref().map_or(0, |d| d.0.len() as u64);
                if self.bytes.saturating_add(size) > MAX_PIC_CACHE_BYTES {
                    return decoded.map(Cow::Owned);
                }
                self.bytes = self.bytes.saturating_add(size);
                e.insert(decoded)
            }
        };
        slot.as_ref().map(Cow::Borrowed)
    }

    /// The chart's primitives for one more page, or `None` once they no longer fit
    /// [`MAX_CHART_PRIMS`](super::MAX_CHART_PRIMS). `render` runs at most once per chart; a chart
    /// that doesn't fit is dropped at once and remembered, so its vectors are never retained.
    pub(super) fn chart(&mut self, key: (usize, usize), render: impl FnOnce() -> Vec<gridcraft_chart::Prim>) -> Option<&[gridcraft_chart::Prim]> {
        if self.rejected_charts.contains(&key) {
            return None;
        }
        let (prims, cost) = match self.charts.remove(&key) {
            Some(cached) => cached,
            None => {
                let prims = render();
                let cost = super::chart_cost(&prims);
                (prims, cost)
            }
        };
        if self.chart_prims.saturating_add(cost) > super::MAX_CHART_PRIMS {
            self.rejected_charts.insert(key);
            return None;
        }
        self.chart_prims += cost;
        Some(&self.charts.entry(key).or_insert((prims, cost)).0)
    }
}

/// Whether a picture decoded into at most `max_w`×`max_h` pixels can still be kept by the PDF.
/// The document's image room only shrinks while it is built, so a picture refused here would be
/// refused on every later page too and is not decoded at all.
fn fits(room: u64, max_w: u32, max_h: u32) -> bool {
    u64::from(max_w).saturating_mul(u64::from(max_h)).saturating_mul(4) <= room
}

/// Cell pictures fit the current cell (or merged-cell) rectangle without changing aspect ratio.
/// `at` (sheet index and cell) keys the decode in `pics`.
pub(super) fn draw_cell_picture(pg: &mut Page, pics: &mut PicCache, at: (usize, CellRef), data: &[u8], rect: (f32, f32, f32, f32), k: f32) {
    let (x, y, w, h) = rect;
    let pad = 2.0 * k;
    let (w, h) = ((w - 2.0 * pad).max(0.0), (h - 2.0 * pad).max(0.0));
    if w <= 0.0 || h <= 0.0 || data.len() > 16 * 1024 * 1024 {
        return;
    }
    let Some((iw, ih)) = crate::io::image_size(data) else { return };
    if iw == 0 || ih == 0 || iw > 8192 || ih > 8192 || u64::from(iw) * u64::from(ih) > 16_000_000 {
        return;
    }
    let (tw, th) = (((w / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32, ((h / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32);
    let room = pg.image_room();
    let Some(image) = pics.get(PicKey::Cell(at.0, at.1, tw, th), || decode_cell_picture(data, tw, th, room)) else { return };
    let (px, px_w, px_h) = &*image;
    let fit = (w / iw as f32).min(h / ih as f32);
    let (pw, ph) = (iw as f32 * fit, ih as f32 * fit);
    pg.image_rgba(Rect::new(x + pad + (w - pw) / 2.0, y + pad + (h - ph) / 2.0, pw, ph), px, [*px_w, *px_h]);
}

/// Decodes a cell picture to RGBA scaled to fit `tw`×`th` pixels, unless the PDF has no `room`
/// left for it.
fn decode_cell_picture(data: &[u8], tw: u32, th: u32, room: u64) -> Option<Decoded> {
    if !fits(room, tw, th) {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(tw, th).to_rgba8();
    let (pw, ph) = (image.width(), image.height());
    Some((image.into_raw(), pw, ph))
}

/// Sheet pixel rectangle of an anchor.
/// Most source lines printed for an equation that has no layout.
pub(super) const MAX_FALLBACK_LINES: usize = 500;

/// The lines of `text` printed in place of an equation that has no layout: those of its first
/// `MAX_SOURCE_BYTES` (a longer source never lays out, and a file can carry megabytes) that fit a
/// frame `h` points tall at `line_h` points per line (at least the first), and never more than
/// [`MAX_FALLBACK_LINES`]. A single `pg.text` call would print every newline as `?`.
pub(super) fn fallback_lines(text: &str, h: f32, line_h: f32) -> impl Iterator<Item = &str> {
    let text = crate::cmd::equation::source_excerpt(text);
    let fit = h / line_h;
    let n = if fit >= MAX_FALLBACK_LINES as f32 {
        MAX_FALLBACK_LINES
    } else if fit >= 1.0 {
        fit as usize
    } else {
        1
    };
    text.lines().take(n)
}

fn anchor_rect(sh: &Sheet, a: &Anchor) -> (f64, f64, f64, f64) {
    (sh.col_left(a.cell.col) + a.dx as f64, sh.row_top(a.cell.row) + a.dy as f64, a.width.max(0.0) as f64, a.height.max(0.0) as f64)
}

/// Decodes an embedded picture to RGBA, downscaled to at most `max_w`×`max_h` pixels, unless the
/// PDF has no `room` left for it.
fn decode_image(data: &[u8], max_w: u32, max_h: u32, room: u64) -> Option<Decoded> {
    let (w, h) = crate::io::image_size(data)?;
    if w == 0 || h == 0 || w as u64 * h as u64 > 60_000_000 || !fits(room, w.min(max_w.max(1)), h.min(max_h.max(1))) {
        return None;
    }
    let img = image::load_from_memory(data).ok()?;
    let img = if img.width() > max_w.max(1) || img.height() > max_h.max(1) { img.thumbnail(max_w.max(1), max_h.max(1)) } else { img };
    let rgba = img.to_rgba8();
    let (pw, ph) = (rgba.width(), rgba.height());
    Some((rgba.into_raw(), pw, ph))
}

/// Draws charts, pictures, shapes and sparklines overlapping the body block of a page.
/// `pics` memoizes decoded pictures for the whole render (one page at a time draws each
/// picture again, but the decode happens once).
pub(super) fn draw_objects(pg: &mut Page, wb: &Workbook, si: usize, sh: &Sheet, b: &Block, pics: &mut PicCache) {
    let block = b.range();
    let (sx0, sy0) = (sh.col_left(block.start.col), sh.row_top(block.start.row));
    let (sx1, sy1) = (sh.col_left(block.end.col.saturating_add(1)), sh.row_top(block.end.row.saturating_add(1)));
    let (bx, by) = (b.xs.first().copied().unwrap_or(0.0), b.ys.first().copied().unwrap_or(0.0));
    let (bw, bh) = (b.xs.last().copied().unwrap_or(bx) - bx, b.ys.last().copied().unwrap_or(by) - by);
    // A line shape has no height by default (a horizontal line), and the canvas draws it; keep
    // those in print too, including when it lies exactly on a page band's top edge. Closed shapes
    // with a zero extent still contribute nothing and stay out.
    let visible = |r: (f64, f64, f64, f64), thin_line: bool| {
        // Top-inclusive, bottom-exclusive: a zero-height line on a band edge prints on one page.
        let vertical = if thin_line { r.1 < sy1 && r.1 + r.3 >= sy0 } else { r.1 < sy1 && r.1 + r.3 > sy0 };
        r.2 > 0.0 && (r.3 > 0.0 || thin_line) && r.0 < sx1 && r.0 + r.2 > sx0 && vertical
    };
    let place = |r: (f64, f64, f64, f64)| {
        (b.text_x(bx + ((r.0 - sx0) as f32) * b.k, r.2 as f32 * b.k), by + ((r.1 - sy0) as f32) * b.k, r.2 as f32 * b.k, r.3 as f32 * b.k)
    };
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    draw_sparklines(pg, wb, si, sh, b, block);
    for (imi, im) in sh.images.iter().enumerate() {
        let r = anchor_rect(sh, &im.anchor);
        if !visible(r, false) {
            continue;
        }
        let (x, y, w, h) = place(r);
        // About 150 dpi is plenty for print.
        let (mw, mh) = (((w / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32, ((h / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32);
        let room = pg.image_room();
        if let Some(decoded) = pics.get(PicKey::Floating(si, imi), || decode_image(&im.data, mw, mh, room)) {
            let (px, pw, ph) = &*decoded;
            pg.image_rgba(Rect::new(x, y, w, h), px, [*pw, *ph]);
        }
    }
    pg.restore();
    // Only a projected 3-D card may leave the print block; ordinary floating shapes stay inside
    // the body so they cannot paint over repeated title rows or the top margin.
    // Room the page must keep for required text: the front runs, drop shadows and outline copies
    // of every 3-D text shape. Decorative extrusion copies may only spend what is left after them,
    // so a later shape's front text still fits when earlier copies would otherwise exhaust the page.
    let mut reserve: usize = sh
        .shapes
        .iter()
        .map(|shp| {
            let r = anchor_rect(sh, &shp.anchor);
            let thin = matches!(shp.kind, ShapeKind::Line | ShapeKind::Arrow);
            if !visible(print_bounds(shp, r, b.scale, b.k), thin) {
                return 0;
            }
            required_text_room(shp, place(r).2, b.scale, b.k)
        })
        .sum();
    for shp in &sh.shapes {
        let r = anchor_rect(sh, &shp.anchor);
        // A rotated camera projects the card and letters outside the anchor, so judge the shape
        // by its projected bounds; a shape whose projection cannot reach the page still skips.
        let thin = matches!(shp.kind, ShapeKind::Line | ShapeKind::Arrow);
        let shown = visible(print_bounds(shp, r, b.scale, b.k), thin);
        if !shown {
            continue;
        }
        let (x, y, w, h) = place(r);
        let projected_card = shp
            .format
            .three_d
            .as_ref()
            .and_then(|td| td.scene.as_ref())
            .and_then(|s| s.camera.rotation.as_ref())
            .is_some_and(|rot| rot.x != 0.0 || rot.y != 0.0 || rot.z != 0.0);
        pg.save();
        if projected_card {
            pg.clip_rect(0.0, 0.0, pg.width(), pg.height());
        } else {
            pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
        }
        if shp.kind == ShapeKind::Equation {
            let ink = rgb_of(shp.line, wb).unwrap_or([0, 0, 0]);
            match shp.math.get(&shp.text) {
                Some(Ok(list)) => crate::cmd::equation::draw_pdf(pg, list, (x, y, w, h), crate::cmd::equation::PADDING * b.k, ink),
                _ => {
                    // No layout (the source does not parse, or the file was past the layout
                    // budget): the source, one text run per line, as many as the frame holds.
                    let line_h = 12.0 * b.scale;
                    // A long line stays inside the frame; this clip nests in the block's.
                    pg.save();
                    pg.clip_rect(x, y, w, h);
                    for (i, line) in fallback_lines(&shp.text, h, line_h).enumerate() {
                        pg.text(x + 2.0 * b.k, y + line_h * (i + 1) as f32, 10.0 * b.scale, Font::Courier, ink, line);
                    }
                    pg.restore();
                }
            }
            pg.restore();
            continue;
        }
        draw_shape(pg, wb, shp, b, (x, y, w, h), &mut reserve);
        pg.restore();
    }
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    for (chi, ch) in sh.charts.iter().enumerate() {
        let r = anchor_rect(sh, &ch.anchor);
        if !visible(r, false) {
            continue;
        }
        let (x, y, _, _) = place(r);
        // As for pictures, each page gets its own copy of the drawing commands.
        let prims = pics.chart((si, chi), || {
            let data = gridcraft_chart::resolve(wb, si, ch);
            gridcraft_chart::render(ch, &data, r.2 as f32, r.3 as f32, &PdfMeasure)
        });
        if let Some(prims) = prims {
            draw_prims(pg, prims, Xf { ox: x, oy: y, k: b.k });
        }
    }
    pg.restore();
}

fn draw_sparklines(pg: &mut Page, wb: &Workbook, si: usize, sh: &Sheet, b: &Block, block: RangeRef) {
    for sp in &sh.sparklines {
        if !block.contains(sp.cell) {
            continue;
        }
        let vals: Vec<Option<f64>> = match gridcraft_calc::evaluate(wb, si, sp.cell, &sp.source) {
            Value::Array(a) => a.iter().take(10_000).map(Value::as_f64).collect(),
            v => vec![v.as_f64()],
        };
        let color = rgb_of(sp.color, wb).unwrap_or([0x15, 0x60, 0x82]);
        let (x, y, w, h) = b.drawn_rect(RangeRef::cell(sp.cell));
        let (wpx, hpx) = (w / b.k, h / b.k);
        let mut prims = gridcraft_chart::render_sparkline_vector(sp.kind, &vals, [color[0], color[1], color[2], 255], sp.markers, wpx, hpx);
        if sh.right_to_left {
            for prim in &mut prims {
                match prim {
                    gridcraft_chart::Prim::Rect { x, w, .. } => *x = wpx - *x - *w,
                    gridcraft_chart::Prim::Line { pts, .. } => pts.iter_mut().for_each(|p| p[0] = wpx - p[0]),
                    gridcraft_chart::Prim::Circle { cx, .. } => *cx = wpx - *cx,
                    _ => {}
                }
            }
        }
        draw_prims(pg, &prims, Xf { ox: x, oy: y, k: b.k });
    }
}

fn draw_shape(pg: &mut Page, wb: &Workbook, shp: &gridcraft_model::Shape, b: &Block, (x, y, w, h): (f32, f32, f32, f32), reserve: &mut usize) {
    let fill = rgb_of(shp.fill, wb);
    // Authored width in points, else the default outline; zero stays a visible hairline.
    let stroke_w = shp.format.stroke_width_pt().map_or((0.75 * b.k).max(0.25), |w| (w as f32 * b.scale).max(0.25));
    let line = rgb_of(shp.line, wb).filter(|_| !shp.format.no_line).map(|c| (c, stroke_w));
    let angle = if shp.rotation.is_finite() { shp.rotation.to_radians() } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let turn = |[px, py]: [f32; 2]| {
        let (dx, dy) = (px - cx, py - cy);
        [cx + dx * cs - dy * sn, cy + dx * sn + dy * cs]
    };
    // A replacement card fills the projected boundary, so its outline waits until after the card.
    type ProjectedStroke = (Vec<[f32; 2]>, ([u8; 3], f32));
    let mut projected_stroke: Option<ProjectedStroke> = None;
    match shp.kind {
        ShapeKind::Ellipse => {
            let pts: Vec<[f32; 2]> = (0..72)
                .map(|i| {
                    let a = i as f32 / 72.0 * std::f32::consts::TAU;
                    turn([x + w / 2.0 + w / 2.0 * a.cos(), y + h / 2.0 + h / 2.0 * a.sin()])
                })
                .collect();
            pg.polygon(&pts, fill, line);
        }
        ShapeKind::Triangle => {
            let pts = [[x + w / 2.0, y], [x + w, y + h], [x, y + h]].map(turn);
            pg.polygon(&pts, fill, line);
        }
        ShapeKind::Line | ShapeKind::Arrow if shp.format.no_line => {}
        ShapeKind::Line | ShapeKind::Arrow => {
            // `no_line` hides the outline on the canvas; print must hide it and the arrowhead too.
            if !shp.format.no_line {
                let c = line.map(|l| l.0).or(fill).unwrap_or([0, 0, 0]);
                let [x0, y0] = turn([x, y]);
                let [x1, y1] = turn([x + w, y + h]);
                pg.stroke_line(x0, y0, x1, y1, (1.0 * b.k).max(0.3), c);
                if shp.kind == ShapeKind::Arrow {
                    let ang = h.atan2(w);
                    let al = 8.0 * b.k;
                    let p = |da: f32| turn([x + w - al * (ang + da).cos(), y + h - al * (ang + da).sin()]);
                    pg.polygon(&[turn([x + w, y + h]), p(0.4), p(-0.4)], Some(c), None);
                }
            }
        }
        _ => {
            // A projected zero-depth card replaces the flat face; painting both leaves the flat
            // one visible beside the projection. The configured outline still prints, on the
            // projected boundary, and a text frame with no card keeps its flat face.
            let rotation = shp.format.three_d.as_ref().and_then(|td| td.scene.as_ref()).and_then(|s| s.camera.rotation.as_ref());
            let projected = rotation.is_some_and(|rot| rot.x != 0.0 || rot.y != 0.0 || rot.z != 0.0);
            let frame = shp.format.tx_box.unwrap_or(matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox | ShapeKind::Equation));
            let card = shp.format.three_d.is_some() && (fill.is_some() || !frame);
            let replaced = projected && card && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox);
            if replaced {
                if let (Some(stroke), Some(rot)) = (line, rotation) {
                    let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| turn(rotate_card(p, [cx, cy], (rot.x, rot.y, rot.z))));
                    projected_stroke = Some((pts.to_vec(), stroke));
                }
            } else {
                let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(turn);
                pg.polygon(&pts, fill, line);
            }
        }
    }
    // A shape's 3-D form is the card itself: side faces, bevel rim and front from the shared
    // chart3d renderer, under the (hollow, for a 3-D WordArt) text. The camera rotation is
    // applied to the card outline here; the shared extruder has no projection of its own.
    let text_box_frame = shp.format.tx_box.unwrap_or(matches!(shp.kind, ShapeKind::TextBox | ShapeKind::WordArt | ShapeKind::Equation));
    let card =
        shp.format.three_d.as_ref().filter(|_| (fill.is_some() || !text_box_frame) && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox));
    // This shape's own required text stays reserved until its last line is drawn, so the first
    // line's decorative copies cannot spend the room a later line of the same shape needs.
    let own_room = required_text_room(shp, w, b.scale, b.k);
    let mut card_front = None;
    if let Some(td) = card {
        let base = fill.unwrap_or([0xC8, 0xC8, 0xC8]);
        // The card's face exists at every depth, an explicit 0 included.
        card_front = Some(base);
        // The accepted depth, not a cap: the canvas draws it too. `text_extrusion` bounds the
        // decorative work with its step and content-room budget instead.
        let depth = (td.format.extrusion_height.unwrap_or(6.0) * b.scale).max(0.0);
        let (rx, ry, rz) = td.scene.as_ref().and_then(|s| s.camera.rotation.as_ref()).map_or((0.0, 0.0, 0.0), |r| (r.x, r.y, r.z));
        let mut outline = vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        for q in &mut outline {
            *q = rotate_card(*q, [cx, cy], (rx, ry, rz));
        }
        // The shape's own rotation is applied to the extruded faces, not before they are extruded:
        // the extruder's depth offset is view-space, so rotating first would turn the offset too.
        draw_card_3d(pg, td, base, depth, &outline, &turn);
    }
    if let Some((pts, stroke)) = projected_stroke {
        pg.polygon(&pts, None, Some(stroke));
    }
    if shp.text.is_empty() {
        *reserve = reserve.saturating_sub(own_room);
        return;
    }
    use gridcraft_model::{ShapeTextAlign, ShapeTextAnchor};
    let fm = &shp.format;
    let text_box = shp.kind == ShapeKind::TextBox;
    let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * b.scale;
    let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
    let color = fm.text_color.and_then(|c| rgb_of(c, wb)).unwrap_or([0, 0, 0]);
    let align = fm.align.unwrap_or(if text_box { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
    let anchor = fm.anchor.unwrap_or(if text_box { ShapeTextAnchor::Top } else { ShapeTextAnchor::Middle });
    let wrap_width = if fm.no_wrap { 1_000_000.0 } else { (w - 4.0 * b.k).max(size) };
    let lines = wrap_lines(&shp.text, font, size, wrap_width, TextDirection::Auto);
    let block_h = lines.len().min(500) as f32 * size * 1.2;
    let mut yy = match anchor {
        ShapeTextAnchor::Top => y + 2.0 * b.k,
        ShapeTextAnchor::Middle => y + (h - block_h) / 2.0,
        ShapeTextAnchor::Bottom => y + h - 2.0 * b.k - block_h,
    } + size * 0.95;
    // A fill-less WordArt or text box has no card: its letters are the solid. The PDF writer has
    // no glyph-outline font engine, so that extrusion is a short back-to-front stack of the same
    // text in the side shade, behind the front text. Material, light rig and bevel come from the
    // shape's `a:sp3d`/`a:scene3d`; ordinary auto-shapes keep no extrusion at all.
    let extrusion = if card.is_none() && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox) {
        let base = fill.or_else(|| shp.format.text_color.and_then(|c| rgb_of(c, wb))).unwrap_or([0x2F, 0x6F, 0xB5]);
        shp.format.three_d.as_ref().and_then(|td| text_extrusion(td, base, b.scale))
    } else {
        None
    };
    // One projection for the card and its front text: the camera's rotation, foreshortening and
    // shear about the shape centre, composed with the shape's own rotation. With no camera the
    // map is the shape rotation alone — the placement the baseline angle drew before.
    let camera = shp.format.three_d.as_ref().and_then(|td| td.scene.as_ref()).and_then(|sc| sc.camera.rotation.as_ref());
    let camera_pos = |p: [f32; 2]| camera.map_or(p, |r| rotate_card(p, [cx, cy], (r.x, r.y, r.z)));
    let linear = {
        let m = camera.map_or([1.0, 0.0, 0.0, 1.0], rotate_card_linear);
        let (fsn, fcs) = (f64::from(sn), f64::from(cs));
        [fcs * m[0] - fsn * m[2], fcs * m[1] - fsn * m[3], fsn * m[0] + fcs * m[2], fsn * m[1] + fcs * m[3]]
    };
    // The configured outline colour, when both the colour and the copies exist: the hollow
    // front styling below applies only while these copies will draw.
    // The writer gives a 3-D WordArt a text outline when it has none (Excel needs it to extrude
    // the letters), so print uses that effective outline too rather than solid text.
    let outline = fm
        .text_outline
        .or_else(|| (shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some()).then_some((gridcraft_model::Color::Rgb(0x1F3864), 1.5)))
        .and_then(|(c, w)| rgb_of(c, wb).map(|c| (c, w)));
    for l in lines.iter().take(500) {
        let lw = gridcraft_pdf::text_width_with_direction(font, size, &l.text, l.direction);
        let lx = match align {
            ShapeTextAlign::Left => x + 2.0 * b.k,
            ShapeTextAlign::Center => x + (w - lw) / 2.0,
            ShapeTextAlign::Right => x + w - 2.0 * b.k - lw,
        };
        // The baseline origin under the same projection the card outline took.
        let at = |dx: f32, dy: f32| -> Affine {
            let [ox, oy] = turn(camera_pos([lx + dx, yy + dy]));
            Affine { linear, origin: Point::new(ox, oy) }
        };
        if let Some(ext) = &extrusion {
            // Leave room for the front run and the other decorative passes before spending the
            // page's content budget on depth copies of this line.
            let per_copy = text_room(&l.text).max(1);
            // Keep the current line's front, shadow and outline copies, and every later shape's
            // required text, before spending the page's content budget on depth copies.
            let line_room = per_copy.saturating_mul(12);
            let affordable = pg.content_room().saturating_sub(*reserve).saturating_sub(line_room) / per_copy;
            let steps = ext.steps.min(affordable);
            // The extruder's depth offset is view-space: it travels with the shape's own
            // rotation but not with the camera, as the canvas's glyph sides extrude too.
            let [fx, fy] = turn(camera_pos([lx, yy]));
            for i in (1..=steps).rev() {
                let t = i as f32 / ext.steps as f32;
                let (dx, dy) = (ext.dx * t, ext.dy * t);
                let origin = Point::new(fx + cs * dx - sn * dy, fy + sn * dx + cs * dy);
                pg.text_transformed_artifact(Affine { linear, origin }, size, font, ext.side, &l.text, l.direction);
            }
            if ext.rim > 0.0 && steps > 0 {
                let (dx, dy) = (-ext.rim, -ext.rim * 1.2);
                let origin = Point::new(fx + cs * dx - sn * dy, fy + sn * dx + cs * dy);
                pg.text_transformed_artifact(Affine { linear, origin }, size, font, ext.top, &l.text, l.direction);
            }
        }
        // WordArt's drop shadow: the line again, offset, in the shadow colour (under the text).
        if let Some(sc) = fm.text_shadow.and_then(|c| rgb_of(c, wb)) {
            let off = (size * 0.06).max(0.5);
            pg.text_transformed_artifact(at(off, off), size, font, sc, &l.text, l.direction);
        }
        // A 3-D WordArt's letters are hollow only while the outline draws them: the front text is
        // then the card colour inside it, as Excel paints a:noFill run text.
        let hollow = shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some() && outline.is_some();
        // WordArt's text outline: eight filled copies as on screen under a card, but a stroked run
        // when there is no card — the copies' filled glyphs would paint the hollow interiors.
        if let Some((oc, ow)) = &outline {
            let width = (*ow * b.scale).clamp(0.25, 20.0);
            if hollow && card_front.is_none() {
                pg.text_transformed_stroked_artifact(at(0.0, 0.0), size, font, (*oc, width), &l.text, l.direction);
            } else {
                let d = (*ow * b.scale / 2.0).clamp(0.25, 20.0);
                for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                    pg.text_transformed_artifact(at(dx * d, dy * d), size, font, *oc, &l.text, l.direction);
                }
            }
        }
        // Without an outline — and for every other shape — the configured colour keeps the text
        // visible instead of disappearing into the card.
        // With no card there is nothing opaque to put inside the hollow letters: leave their
        // interior unpainted so the cell behind shows through, as Excel's a:noFill run text does.
        match (hollow, card_front) {
            // Keep one logical (non-artifact) run for extraction without painting over the cell.
            (true, None) => pg.text_transformed_invisible(at(0.0, 0.0), size, font, &l.text, l.direction),
            (true, Some(base)) => pg.text_transformed(at(0.0, 0.0), size, font, base, &l.text, l.direction),
            (false, _) => pg.text_transformed(at(0.0, 0.0), size, font, color, &l.text, l.direction),
        }
        yy += size * 1.2;
    }
    *reserve = reserve.saturating_sub(own_room);
}
/// A shape's card solid: sides, bevel rim and front at positive depth, the camera-projected face
/// alone at zero depth (the front text is projected too), and nothing when the card is flat.
fn draw_card_3d(pg: &mut Page, td: &gridcraft_model::Shape3d, base: [u8; 3], depth: f32, outline: &[[f32; 2]], turn: &impl Fn([f32; 2]) -> [f32; 2]) {
    if depth <= 0.0 {
        // The face exists at every depth: paint it even when it is flat (a fallback card with an
        // automatic fill has no flat polygon of its own).
        let face: Vec<[f32; 2]> = outline.iter().map(|q| turn(*q)).collect();
        pg.polygon(&face, Some(base), None);
        return;
    }
    let (shape, scene) = drawing_3d(td);
    let outline64: Vec<[f64; 2]> = outline.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect();
    let mesh = craft_drawingml::chart3d::render::extrude_outline(
        &outline64,
        f64::from(depth),
        Some(&shape),
        scene.as_ref(),
        [base[0], base[1], base[2], 255],
    );
    // Sides and front first, the bevel rim last: `extrude_outline` emits the rim inset inside the
    // front polygon, so a front painted after it would hide the bevel.
    let mut rim = Vec::new();
    for face in mesh.faces {
        if let craft_drawingml::chart3d::render::Face::Polygon { points, fill, depth: d, .. } = face {
            let pts: Vec<[f32; 2]> = points.iter().map(|q| turn([q[0] as f32, q[1] as f32])).collect();
            if d > 0.0 && d < 1.0 {
                rim.push((pts, fill));
            } else {
                pg.polygon(&pts, Some([fill[0], fill[1], fill[2]]), None);
            }
        }
    }
    for (pts, fill) in rim {
        pg.polygon(&pts, Some([fill[0], fill[1], fill[2]]), None);
    }
}

/// Upper bound on the content-stream bytes a text run can add: every character may start its own
/// font run (font selection, text matrix, string and `Tj`), plus the fill colour and `BT`/`ET`.
fn text_room(text: &str) -> usize {
    text.chars().count().saturating_mul(48).saturating_add(256)
}

/// The page bytes a 3-D text shape's required passes take: the front run, its drop shadow and its
/// eight outline copies on every wrapped line.
fn required_text_room(shp: &gridcraft_model::Shape, w: f32, scale: f32, k: f32) -> usize {
    if !matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox) || shp.text.is_empty() {
        return 0;
    }
    let fm = &shp.format;
    let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * scale;
    let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
    let wrap_width = if fm.no_wrap { 1_000_000.0 } else { (w - 4.0 * k).max(size) };
    let lines = wrap_lines(&shp.text, font, size, wrap_width, TextDirection::Auto);
    // A 3-D WordArt always draws the effective outline, even when none is stored. With no card it
    // is one stroked run; with a card, eight filled copies as on screen.
    let wordart_3d = shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some();
    let outlined = fm.text_outline.is_some() || wordart_3d;
    let frame = fm.tx_box.unwrap_or(matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox | ShapeKind::Equation));
    let card = shp.format.three_d.is_some() && (!frame || !matches!(shp.fill, gridcraft_model::Color::Auto));
    // Only a hollow WordArt without a card is one stroked run; every other outlined text draws
    // the eight filled copies.
    let outline_copies = if outlined { if wordart_3d && !card { 1 } else { 8 } } else { 0 };
    let copies = 1 + usize::from(fm.text_shadow.is_some()) + outline_copies;
    lines.iter().take(500).map(|l| text_room(&l.text).saturating_mul(copies)).sum()
}

/// The sheet-space AABB of a 3-D shape's projected card, or `None` without a camera rotation.
fn projected_bounds(shp: &gridcraft_model::Shape, (x, y, w, h): (f64, f64, f64, f64)) -> Option<(f64, f64, f64, f64)> {
    let rot = shp.format.three_d.as_ref()?.scene.as_ref()?.camera.rotation.as_ref()?;
    if rot.x == 0.0 && rot.y == 0.0 && rot.z == 0.0 {
        return None;
    }
    let (cx, cy) = ((x + w / 2.0) as f32, (y + h / 2.0) as f32);
    let angle = if shp.rotation.is_finite() { shp.rotation.to_radians() } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for q in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
        let p = rotate_card([q[0] as f32, q[1] as f32], [cx, cy], (rot.x, rot.y, rot.z));
        let (dx, dy) = (p[0] - cx, p[1] - cy);
        let p = [cx + dx * cs - dy * sn, cy + dx * sn + dy * cs];
        (min_x, min_y) = (min_x.min(p[0]), min_y.min(p[1]));
        (max_x, max_y) = (max_x.max(p[0]), max_y.max(p[1]));
    }
    Some((f64::from(min_x), f64::from(min_y), f64::from(max_x - min_x), f64::from(max_y - min_y)))
}

/// The bounds a shape can paint into: its camera-projected card (or anchor) grown by the
/// extrusion reach, which exists with or without a camera rotation.
fn print_bounds(shp: &gridcraft_model::Shape, r: (f64, f64, f64, f64), scale: f32, k: f32) -> (f64, f64, f64, f64) {
    let projected = projected_bounds(shp, r).unwrap_or(r);
    // A non-replaced shape still paints its shape-rotated flat face, which the projected card
    // does not cover.
    let flat = rotated_flat_bounds(shp, r);
    let (mut x0, mut y0) = (projected.0.min(flat.0), projected.1.min(flat.1));
    let (mut x1, mut y1) = ((projected.0 + projected.2).max(flat.0 + flat.2), (projected.1 + projected.3).max(flat.1 + flat.3));
    // Unwrapped text paints past the anchor; the cull has to see the same measured extent.
    if shp.format.no_wrap && !shp.text.is_empty() && shp.kind != ShapeKind::Equation {
        let fm = &shp.format;
        let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * 96.0 / 72.0;
        let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
        // `no_wrap` still wraps at the renderer's 1,000,000 page points; in this function's sheet
        // units that limit is `k` larger. Measure the lines the renderer would draw, not just the
        // newline-delimited ones.
        let wrapped = wrap_lines(&shp.text, font, size, 1_000_000.0 * k, TextDirection::Auto);
        let mut widest = 0.0f32;
        for line in &wrapped {
            widest = widest.max(gridcraft_pdf::text_width_with_direction(font, size, &line.text, TextDirection::Auto));
        }
        let lines = wrapped.len() as f64;
        let widest = f64::from(widest);
        let height = lines * f64::from(size) * 1.2;
        // The renderer positions text from the *unrotated* anchor rectangle, with its padding,
        // alignment and vertical anchor; rotate that box, not the rotated AABB.
        let text_box = shp.kind == ShapeKind::TextBox;
        let pad = 2.0;
        let align = fm.align.unwrap_or(if text_box { gridcraft_model::ShapeTextAlign::Left } else { gridcraft_model::ShapeTextAlign::Center });
        let left = match align {
            gridcraft_model::ShapeTextAlign::Left => r.0 + pad,
            gridcraft_model::ShapeTextAlign::Center => r.0 + (r.2 - widest) / 2.0,
            gridcraft_model::ShapeTextAlign::Right => r.0 + r.2 - pad - widest,
        };
        let anchor = fm.anchor.unwrap_or(if text_box { gridcraft_model::ShapeTextAnchor::Top } else { gridcraft_model::ShapeTextAnchor::Middle });
        let top = match anchor {
            gridcraft_model::ShapeTextAnchor::Top => r.1 + pad,
            gridcraft_model::ShapeTextAnchor::Middle => r.1 + (r.3 - height) / 2.0,
            gridcraft_model::ShapeTextAnchor::Bottom => r.1 + r.3 - pad - height,
        };
        let angle = if shp.rotation.is_finite() { f64::from(shp.rotation.to_radians()) } else { 0.0 };
        let (sn, cs) = angle.sin_cos();
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        let camera = shp.format.three_d.as_ref().and_then(|td| td.scene.as_ref()).and_then(|s| s.camera.rotation.as_ref());
        let corners = [[left, top], [left + widest, top], [left + widest, top + height], [left, top + height]];
        for [px, py] in corners {
            // The drawn text is camera-projected, then shape-rotated.
            let [qx, qy] = match camera {
                Some(r) => rotate_card([px as f32, py as f32], [cx as f32, cy as f32], (r.x, r.y, r.z)).map(f64::from),
                None => [px, py],
            };
            let (dx, dy) = (qx - cx, qy - cy);
            let (qx, qy) = (cx + dx * cs - dy * sn, cy + dx * sn + dy * cs);
            x0 = x0.min(qx);
            y0 = y0.min(qy);
            x1 = x1.max(qx);
            y1 = y1.max(qy);
        }
    }
    let reach = if shp.format.three_d.is_some() {
        let depth = shp.format.three_d.as_ref().and_then(|td| td.format.extrusion_height).unwrap_or(6.0) * scale / k.max(1e-6);
        f64::from(depth.abs() * 1.1)
    } else {
        0.0
    };
    (x0 - reach, y0 - reach, x1 - x0 + reach * 2.0, y1 - y0 + reach * 2.0)
}

/// The AABB of the shape-rotated (not camera-projected) flat rectangle.
fn rotated_flat_bounds(shp: &gridcraft_model::Shape, (x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let angle = if shp.rotation.is_finite() { f64::from(shp.rotation.to_radians()) } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for [px, py] in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
        let (dx, dy) = (px - cx, py - cy);
        let (px, py) = (cx + dx * cs - dy * sn, cy + dx * sn + dy * cs);
        (min_x, min_y) = (min_x.min(px), min_y.min(py));
        (max_x, max_y) = (max_x.max(px), max_y.max(py));
    }
    (min_x, min_y, max_x - min_x, max_y - min_y)
}

/// Rotates a card corner around `center` by the camera rotation, foreshortening the axes the
/// camera turns away from (the shared extruder projects nothing itself).
fn rotate_card([px, py]: [f32; 2], [cx, cy]: [f32; 2], (rx, ry, rz): (f32, f32, f32)) -> [f32; 2] {
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return [px, py];
    }
    let (_, cxr) = rx.to_radians().sin_cos();
    let (_, cyr) = ry.to_radians().sin_cos();
    let (sz, cz) = rz.to_radians().sin_cos();
    let (sx, sy) = (px - cx, py - cy);
    let (sx, sy) = (sx * cz - sy * sz, sx * sz + sy * cz);
    let (sinx, siny) = (rx.to_radians().sin(), ry.to_radians().sin());
    [cx + sx * cyr.abs().max(0.1) + sy * siny * 0.35, cy + sy * cxr.abs().max(0.1) - sx * sinx * 0.35]
}

/// The linear part `[l00, l01, l10, l11]` of [`rotate_card`]: rotation about the depth axis,
/// then the foreshortening and oblique shear, about the shape centre. The front text is drawn
/// under this map so card and letters share one projection.
fn rotate_card_linear(r: &gridcraft_model::Rotation3d) -> [f64; 4] {
    let (rx, ry, rz) = (f64::from(r.x), f64::from(r.y), f64::from(r.z));
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return [1.0, 0.0, 0.0, 1.0];
    }
    let (sinx, cosx) = rx.to_radians().sin_cos();
    let (siny, cosy) = ry.to_radians().sin_cos();
    let (sinz, cosz) = rz.to_radians().sin_cos();
    let (sx, sy) = (cosy.abs().max(0.1), cosx.abs().max(0.1));
    // S · R with S the scale/shear and R the z rotation, matching `rotate_card` point for point.
    [sx * cosz + siny * 0.35 * sinz, -sx * sinz + siny * 0.35 * cosz, -sinx * 0.35 * cosz + sy * sinz, sinx * 0.35 * sinz + sy * cosz]
}

/// A fill-less WordArt's letters extruded as a short stack of the same text (the PDF writer has
/// no glyph-outline font engine): `steps` copies from the front back along the view-space depth
/// offset, in the side shade, plus a lighter bevel fringe. `None` at depth 0.
struct TextExtrusion {
    steps: usize,
    dx: f32,
    dy: f32,
    side: [u8; 3],
    top: [u8; 3],
    rim: f32,
}

fn text_extrusion(td: &gridcraft_model::Shape3d, base: [u8; 3], scale: f32) -> Option<TextExtrusion> {
    use craft_drawingml::chart3d::render;
    // The accepted depth, as the card and canvas draw it; the step cap bounds the copy count.
    let depth = (td.format.extrusion_height.unwrap_or(6.0) * scale).max(0.0);
    if depth <= 0.0 {
        return None;
    }
    let (shape, scene) = drawing_3d(td);
    let shading = render::Shading::new(Some(&shape), scene.as_ref());
    let rgba = [base[0], base[1], base[2], 255];
    let side = shading.color(rgba, render::FaceKind::Side);
    let top = render::shade(shading.color(rgba, render::FaceKind::Top), 1.12);
    let steps = ((depth / 1.2).ceil() as usize).clamp(2, 24);
    let rim = td.format.bevel_top.as_ref().map_or(0.0, |bevel| (bevel.width.min(bevel.height) * scale / 3.0).clamp(0.25, 4.0));
    Some(TextExtrusion { steps, dx: depth * 0.35, dy: depth, side: [side[0], side[1], side[2]], top: [top[0], top[1], top[2]], rim })
}

/// The shape's `a:sp3d`/`a:scene3d` as the shared chart 3-D renderer's types.
fn drawing_3d(td: &gridcraft_model::Shape3d) -> (craft_drawingml::chart3d::Shape3D, Option<craft_drawingml::chart3d::Scene3D>) {
    let bevel = |b: &gridcraft_model::Bevel3d| craft_drawingml::chart3d::Bevel {
        width: f64::from(b.width),
        height: f64::from(b.height),
        preset: b.preset.xml().to_string(),
    };
    let rotation = |r: &gridcraft_model::Rotation3d| craft_drawingml::chart3d::Rotation3D { x: f64::from(r.x), y: f64::from(r.y), z: f64::from(r.z) };
    let shape = craft_drawingml::chart3d::Shape3D {
        bevel_top: td.format.bevel_top.as_ref().map(bevel),
        bevel_bottom: td.format.bevel_bottom.as_ref().map(bevel),
        material: td.format.material.clone(),
        extrusion_height: td.format.extrusion_height.map(f64::from),
        contour_width: td.format.contour_width.map(f64::from),
        z: td.format.z.map(f64::from),
    };
    let scene = td.scene.as_ref().map(|scene| craft_drawingml::chart3d::Scene3D {
        camera: craft_drawingml::chart3d::Camera3D {
            preset: scene.camera.preset.clone(),
            fov: scene.camera.fov.map(f64::from),
            zoom: scene.camera.zoom.map(f64::from),
            rotation: scene.camera.rotation.as_ref().map(rotation),
        },
        light: craft_drawingml::chart3d::LightRig {
            rig: scene.light.rig.clone(),
            direction: scene.light.direction.clone(),
            rotation: scene.light.rotation.as_ref().map(rotation),
        },
        backdrop: scene.backdrop.clone(),
    });
    (shape, scene)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_room_covers_a_font_run_per_character() {
        // Alternating WinAnsi and CID characters make the writer start a font run for every
        // character, so the old `4 * len + 160` bound (a whole encoded copy) was far too small.
        let text = "aЖ".repeat(20);
        let mut doc = gridcraft_pdf::PdfDoc::new();
        let page = doc.add_page(200.0, 200.0);
        let before = page.content_room();
        page.text_transformed_artifact(
            Affine { linear: [1.0, 0.0, 0.0, 1.0], origin: Point::new(10.0, 100.0) },
            12.0,
            Font::Helvetica,
            [0, 0, 0],
            &text,
            TextDirection::Auto,
        );
        let used = before - page.content_room();
        assert!(used > text.len() * 4 + 160, "the per-character runs exceed a single encoded copy: {used}");
        assert!(used <= text_room(&text), "the budget bound covers the encoded run: {used} <= {}", text_room(&text));
    }

    #[test]
    fn required_text_room_counts_the_shadow_and_outline_copies() {
        let mut shp = gridcraft_model::Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: gridcraft_model::Anchor::default(),
            fill: gridcraft_model::Color::Auto,
            line: gridcraft_model::Color::Auto,
            text: "AB".into(),
            format: gridcraft_model::ShapeFormat::default(),
            rotation: 0.0,
            math: Default::default(),
        };
        let plain = required_text_room(&shp, 200.0, 1.0, 1.0);
        shp.format.text_shadow = Some(gridcraft_model::Color::Rgb(0));
        // A 3-D format plus an explicit fill makes a card, so the outline is eight filled copies.
        shp.format.three_d = Some(gridcraft_model::Shape3d::default());
        shp.fill = gridcraft_model::Color::Rgb(0x112233);
        shp.format.text_outline = Some((gridcraft_model::Color::Rgb(0), 1.0));
        let decorated = required_text_room(&shp, 200.0, 1.0, 1.0);
        assert_eq!(decorated, plain * 10, "the shadow and eight outline copies hold their page room");
        // A hollow WordArt with no card is one stroked run, not eight fills.
        let mut hollow = shp.clone();
        hollow.fill = gridcraft_model::Color::Auto;
        let stroked = required_text_room(&hollow, 200.0, 1.0, 1.0);
        assert!(stroked < decorated, "a stroked outline reserves less than eight filled copies");
    }

    #[test]
    fn unrotated_3d_bounds_include_the_extrusion_reach() {
        let mut shp = gridcraft_model::Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: gridcraft_model::Anchor::default(),
            fill: gridcraft_model::Color::Auto,
            line: gridcraft_model::Color::Auto,
            text: "A".into(),
            format: gridcraft_model::ShapeFormat::default(),
            rotation: 0.0,
            math: Default::default(),
        };
        let r = (0.0, 0.0, 10.0, 10.0);
        assert_eq!(print_bounds(&shp, r, 1.0, 1.0), r, "no 3-D, no reach");
        shp.format.three_d =
            Some(gridcraft_model::Shape3d { format: gridcraft_model::Sp3d { extrusion_height: Some(100.0), ..Default::default() }, scene: None });
        let b = print_bounds(&shp, r, 1.0, 1.0);
        assert_eq!((b.0, b.1), (-110.0, -110.0), "an unrotated extrusion still reaches 110 units");
        assert_eq!((b.2, b.3), (230.0, 230.0), "both sides of the anchor grow by the reach");
    }

    #[test]
    fn text_extrusion_uses_the_accepted_depth() {
        let td = gridcraft_model::Shape3d { format: gridcraft_model::Sp3d { extrusion_height: Some(300.0), ..Default::default() }, scene: None };
        let ext = text_extrusion(&td, [0, 0, 0], 1.0).expect("a positive depth extrudes");
        assert_eq!(ext.dy, 300.0, "the accepted depth is not capped");
        assert_eq!(ext.dx, 105.0);
        assert_eq!(ext.steps, 24, "the step cap bounds the copy count");
    }

    #[test]
    fn flat_face_bounds_cover_a_rotated_rectangle() {
        let shp = gridcraft_model::Shape {
            id: 1,
            kind: ShapeKind::Rectangle,
            anchor: gridcraft_model::Anchor::default(),
            fill: gridcraft_model::Color::Auto,
            line: gridcraft_model::Color::Auto,
            text: String::new(),
            format: gridcraft_model::ShapeFormat::default(),
            rotation: 45.0,
            math: Default::default(),
        };
        let b = rotated_flat_bounds(&shp, (0.0, 0.0, 40.0, 40.0));
        assert!((b.2 - 40.0 * 2f64.sqrt()).abs() < 0.01 && (b.3 - 40.0 * 2f64.sqrt()).abs() < 0.01, "rotated AABB: {b:?}");
        // The unrotated shape keeps the anchor rectangle.
        let mut flat = shp.clone();
        flat.rotation = 0.0;
        assert_eq!(rotated_flat_bounds(&flat, (5.0, 6.0, 40.0, 20.0)), (5.0, 6.0, 40.0, 20.0));
    }
}
