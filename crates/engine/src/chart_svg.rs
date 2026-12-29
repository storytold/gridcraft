//! Charts as inline SVG for Save as Web Page: the chart crate's drawing primitives, text included.

use std::fmt::Write as _;

use gridcraft_chart::{HAlign, Prim, Rgba, VAlign};
use gridcraft_model::{Chart, ChartTextFormat, Workbook};

use crate::io::esc;

/// Widest or tallest chart written; larger anchors are clamped.
const MAX_SIDE: f32 = 16_384.0;

/// Most bytes of SVG written for the charts of one web page together. A chart past what is
/// left makes the export fail rather than grow without bound or be dropped without a word.
pub(crate) const MAX_PAGE_SVG_BYTES: usize = 64 * 1024 * 1024;

struct HelveticaMeasure;

impl gridcraft_chart::Measure for HelveticaMeasure {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
        gridcraft_pdf::text_width(if bold { gridcraft_pdf::Font::HelveticaBold } else { gridcraft_pdf::Font::Helvetica }, size, text)
    }

    /// SVG paints the configured family (`font-family` in the `<text>` element), so titles and
    /// data labels must be fitted with that family's metrics rather than Helvetica's: a narrow
    /// Courier title measured as Helvetica would pass fitting and then be clipped by the chart.
    fn text_width_styled(&self, text: &str, size: f32, bold: bool, format: &ChartTextFormat) -> f32 {
        let family = gridcraft_pdf::Font::family_for(format.name.as_deref().unwrap_or("Helvetica"));
        gridcraft_pdf::text_width(gridcraft_pdf::Font::styled(family, bold, format.italic.unwrap_or(false)), size, text)
    }
}

/// `chart` of sheet `sheet` as an `<svg>` element placed by `style`, `None` for a degenerate size,
/// or an error for an element longer than `budget` bytes. `chart_index` namespaces the picture
/// symbols so several charts appended to one page keep distinct ids.
#[allow(clippy::too_many_arguments)]
pub(crate) fn chart_svg(
    wb: &Workbook,
    sheet: usize,
    chart: &Chart,
    chart_index: usize,
    style: &str,
    budget: usize,
    prep_used: &mut usize,
    prep_budget: usize,
) -> crate::Result<Option<String>> {
    let (w, h) = (chart.anchor.width.min(MAX_SIDE), chart.anchor.height.min(MAX_SIDE));
    if !(w >= 1.0 && h >= 1.0) {
        return Ok(None);
    }
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let prims = gridcraft_chart::render(chart, &data, w, h, &HelveticaMeasure);
    match prims_svg_within_with_prep(&prims, w, h, style, budget, chart_index, prep_used, prep_budget) {
        Some(svg) => Ok(Some(svg)),
        None => Err(crate::EngineError::Other(format!(
            "the charts would make the web page over {} MiB. Save as .xlsx or PDF instead.",
            MAX_PAGE_SVG_BYTES / (1024 * 1024)
        ))),
    }
}

#[cfg(test)]
fn prims_svg(prims: &[Prim], w: f32, h: f32, style: &str) -> String {
    prims_svg_within(prims, w, h, style, usize::MAX, 0).unwrap_or_default()
}

/// One exported picture payload: the original bytes when the whole source is displayed, or a
/// PNG holding only the pixels the crop and clip polygon can display.
enum ExportBytes<'a> {
    Original(&'a [u8], &'a str),
    Sanitized(Vec<u8>),
}

impl<'a> ExportBytes<'a> {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Original(data, _) => data,
            Self::Sanitized(data) => data,
        }
    }

    fn mime(&self) -> &'a str {
        match self {
            Self::Original(_, mime) => mime,
            Self::Sanitized(_) => "image/png",
        }
    }
}

/// One distinct picture payload and the primitives that display it, collected before any
/// pixel-size work so a payload is prepared, admitted and released one at a time.
struct PictureGroup<'a> {
    data: &'a std::sync::Arc<Vec<u8>>,
    mime: &'a str,
    /// A primitive displays the whole source (no crop and no clip): nothing is hidden.
    full: bool,
    draws: Vec<PictureDraw<'a>>,
}

struct PictureDraw<'a> {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    crop: Option<[f32; 4]>,
    clip: Option<&'a [[f32; 2]]>,
}

/// Result of preparing one payload within the chart's preparation budget.
enum PreparedPicture<'a> {
    /// The payload cannot be exported (undecodable or hides everything); omit it.
    Omit,
    /// Preparing it would exceed the budget left: fail the chart deliberately before allocating
    /// its mask or decoding it.
    Exceeded,
    Ready(ExportBytes<'a>),
}

fn picture_dimensions(data: &[u8]) -> Option<(usize, usize)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    let (w, h) = (w as usize, h as usize);
    (w > 0
        && h > 0
        && w as u32 <= gridcraft_chart::MAX_PICTURE_SIDE
        && h as u32 <= gridcraft_chart::MAX_PICTURE_SIDE
        && (w as u64).saturating_mul(h as u64) <= gridcraft_chart::MAX_PICTURE_PIXELS)
        .then_some((w, h))
}

fn decode_rgba(data: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(gridcraft_chart::MAX_PICTURE_DECODE_BYTES);
    reader.limits(limits);
    let image = reader.decode().ok()?.to_rgba8();
    (image.width() as usize == w && image.height() as usize == h).then_some(image.into_raw())
}
/// Source-pixel window one picture draw can touch: the crop window intersected with the clip
/// polygon's mapped bounding box padded by one pixel for the boundary pass, plus the pixel/edge
/// work its scan costs. A draw with no clip scans its crop window.
#[allow(clippy::too_many_arguments)]
fn mask_scan_window(
    sw: usize,
    sh: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    crop: Option<[f32; 4]>,
    clip: Option<&[[f32; 2]]>,
) -> ((usize, usize, usize, usize), u64) {
    let [l0, t0, r0, b0] = crop.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let (l, r) = (l0.min(r0), l0.max(r0));
    let (t, b) = (t0.min(b0), t0.max(b0));
    let cx0 = ((l * sw as f32).floor() as usize).min(sw - 1);
    let cx1 = ((r * sw as f32).ceil() as usize).clamp(cx0 + 1, sw);
    let cy0 = ((t * sh as f32).floor() as usize).min(sh - 1);
    let cy1 = ((b * sh as f32).ceil() as usize).clamp(cy0 + 1, sh);
    let Some(clip) = clip else {
        let window = (cx0, cx1, cy0, cy1);
        return (window, (cx1 - cx0) as u64 * (cy1 - cy0) as u64);
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in clip {
        let sx = (l0 + (r0 - l0) * ((p[0] - x) / w)) * sw as f32;
        let sy = (t0 + (b0 - t0) * ((p[1] - y) / h)) * sh as f32;
        min_x = min_x.min(sx);
        min_y = min_y.min(sy);
        max_x = max_x.max(sx);
        max_y = max_y.max(sy);
    }
    // One pixel beyond the polygon's mapped bounding box keeps the boundary pass's pixels.
    let bx0 = (min_x.floor() - 1.0).clamp(0.0, sw as f32) as usize;
    let bx1 = (max_x.ceil() + 1.0).clamp(0.0, sw as f32) as usize;
    let by0 = (min_y.floor() - 1.0).clamp(0.0, sh as f32) as usize;
    let by1 = (max_y.ceil() + 1.0).clamp(0.0, sh as f32) as usize;
    let (x0, x1) = (cx0.max(bx0), cx1.min(bx1));
    let (y0, y1) = (cy0.max(by0), cy1.min(by1));
    if x0 >= x1 || y0 >= y1 {
        return ((0, 0, 0, 0), 0);
    }
    let area = (x1 - x0) as u64 * (y1 - y0) as u64;
    let work = area.saturating_add((y1 - y0) as u64 * clip.len() as u64);
    ((x0, x1, y0, y1), work)
}

/// Marks the source pixels one picture primitive can display in `mask`: the crop window, plus
/// every pixel whose square intersects the clip polygon. A pixel is kept when its centre is
/// inside or any part of it overlaps the visible region, so a 1×1 picture stretched over a
/// doughnut ring is not dropped just because its centre falls in the hole. Pixels wholly outside
/// the region stay unmarked and are zeroed before export.
#[allow(clippy::too_many_arguments)]
fn mark_visible_pixels(mask: &mut [bool], sw: usize, sh: usize, x: f32, y: f32, w: f32, h: f32, crop: Option<[f32; 4]>, clip: Option<&[[f32; 2]]>) {
    let ((x0, x1, y0, y1), _) = mask_scan_window(sw, sh, x, y, w, h, crop, clip);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let [l0, t0, r0, b0] = crop.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let Some(clip) = clip else {
        for py in y0..y1 {
            for px in x0..x1 {
                mask[py * sw + px] = true;
            }
        }
        return;
    };
    // Map the clip polygon into source-pixel coordinates; the signed crop keeps a mirrored
    // crop's direction, so the visible part of the source is the same region the SVG shows.
    let mapped: Vec<[f32; 2]> =
        clip.iter().map(|p| [(l0 + (r0 - l0) * ((p[0] - x) / w)) * sw as f32, (t0 + (b0 - t0) * ((p[1] - y) / h)) * sh as f32]).collect();
    let mut xs: Vec<f32> = Vec::new();
    for py in y0..y1 {
        // Pixels whose centres the polygon covers.
        let scan = py as f32 + 0.5;
        xs.clear();
        for (k, p) in mapped.iter().enumerate() {
            let q = mapped.get((k + 1) % mapped.len()).copied().unwrap_or(*p);
            if (p[1] > scan) != (q[1] > scan) {
                let cx = p[0] + (scan - p[1]) * (q[0] - p[0]) / (q[1] - p[1]);
                if cx.is_finite() {
                    xs.push(cx);
                }
            }
        }
        xs.sort_by(f32::total_cmp);
        let pairs = xs.as_chunks::<2>().0;
        let mut span = 0;
        for px in x0..x1 {
            let xc = px as f32 + 0.5;
            while span < pairs.len() && pairs[span][1] <= xc {
                span += 1;
            }
            if span < pairs.len() && pairs[span][0] <= xc {
                mask[py * sw + px] = true;
            }
        }
        // Pixels whose square intersects the polygon boundary, even when their centre is outside
        // the region. A segment crossing this row spans a continuous x range, so every column it
        // covers touches the segment.
        let row_top = py as f32;
        let row_bottom = row_top + 1.0;
        for (k, p) in mapped.iter().enumerate() {
            let q = mapped.get((k + 1) % mapped.len()).copied().unwrap_or(*p);
            let (py0, py1) = (p[1].min(q[1]), p[1].max(q[1]));
            if py1 < row_top || py0 > row_bottom {
                continue;
            }
            let (lo, hi) = if p[1] == q[1] {
                if p[1] < row_top || p[1] > row_bottom {
                    continue;
                }
                (p[0].min(q[0]), p[0].max(q[0]))
            } else {
                let ya = py0.max(row_top);
                let yb = py1.min(row_bottom);
                if ya > yb {
                    continue;
                }
                let x_at = |y: f32| p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]);
                let (xa, xb) = (x_at(ya), x_at(yb));
                (xa.min(xb), xa.max(xb))
            };
            if !(lo.is_finite() && hi.is_finite()) {
                continue;
            }
            let first = (lo.floor().max(x0 as f32) as usize).min(x1);
            let last = (hi.ceil().max(x0 as f32) as usize).min(x1);
            for px in first..last {
                mask[py * sw + px] = true;
            }
        }
    }
}

/// The distinct picture payloads in `prims`, in first-use order. Tiles that share an allocation
/// share one group, so a patterned picture fill is encoded once rather than once per tile.
fn collect_picture_groups<'a>(prims: &'a [Prim]) -> Vec<PictureGroup<'a>> {
    let mut groups: Vec<PictureGroup<'a>> = Vec::new();
    for p in prims {
        let Prim::Image { x, y, w, h, data, mime, alpha, source, clip } = p else { continue };
        let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
        if data.is_empty() || alpha <= 0.0 || !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || *w <= 0.0 || *h <= 0.0 {
            continue;
        }
        let crop = source.and_then(full_crop);
        let clip: Option<&'a [[f32; 2]]> = clip.as_deref().filter(|pts| pts.len() >= 3 && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
        let index = match groups.iter().position(|g| std::sync::Arc::ptr_eq(g.data, data) && g.mime == mime.as_str()) {
            Some(i) => i,
            None => {
                groups.push(PictureGroup { data, mime: mime.as_str(), full: false, draws: Vec::new() });
                groups.len() - 1
            }
        };
        let group = &mut groups[index];
        if crop.is_none() && clip.is_none() {
            // A full-source draw needs no mask: drop any clipped draws seen so far, whose scans
            // would otherwise be charged for work a full-source group never performs.
            group.full = true;
            group.draws.clear();
            continue;
        }
        if group.full {
            continue;
        }
        group.draws.push(PictureDraw { x: *x, y: *y, w: *w, h: *h, crop, clip });
    }
    groups
}

/// Whether an HTML renderer can display the payload without a decoder from this build.
fn browser_image_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/bmp")
}

/// Prepares one payload, charging the mask scan work, the mask, decoded RGBA and re-encoded PNG
/// to the chart's preparation allowance so several large clipped fills cannot accumulate memory
/// or scan work before the SVG size check runs. Masks and intermediate buffers are released
/// before returning.
fn prepare_picture<'a>(group: &PictureGroup<'a>, prep_used: &mut usize, budget: usize) -> PreparedPicture<'a> {
    if group.full && browser_image_mime(group.mime) {
        return PreparedPicture::Ready(ExportBytes::Original(group.data, group.mime));
    }
    let Some((sw, sh)) = picture_dimensions(group.data) else { return PreparedPicture::Omit };
    let pixels = sw.saturating_mul(sh);
    // Charge the bool mask and its decoded RGBA buffer before allocating either: both are live
    // together while the mask is applied. Each draw's visible-window scan work is charged too,
    // so a shared payload with many tiled clipped draws cannot keep the scanner busy past budget.
    let mut scan_work: u64 = 0;
    for draw in &group.draws {
        let (_, work) = mask_scan_window(sw, sh, draw.x, draw.y, draw.w, draw.h, draw.crop, draw.clip);
        scan_work = scan_work.saturating_add(work);
    }
    let cost = pixels.saturating_mul(5).saturating_add(usize::try_from(scan_work).unwrap_or(usize::MAX));
    if prep_used.saturating_add(cost) > budget {
        return PreparedPicture::Exceeded;
    }
    *prep_used = prep_used.saturating_add(cost);
    let mut mask = if group.full { vec![true; pixels] } else { vec![false; pixels] };
    if !group.full {
        for draw in &group.draws {
            mark_visible_pixels(&mut mask, sw, sh, draw.x, draw.y, draw.w, draw.h, draw.crop, draw.clip);
        }
    }
    if !mask.iter().any(|&visible| visible) {
        return PreparedPicture::Omit;
    }
    if mask.iter().all(|&visible| visible) && browser_image_mime(group.mime) {
        return PreparedPicture::Ready(ExportBytes::Original(group.data, group.mime));
    }
    let Some(mut pixels) = decode_rgba(group.data, sw, sh) else { return PreparedPicture::Omit };
    for (i, &visible) in mask.iter().enumerate() {
        if !visible {
            pixels[i * 4..i * 4 + 4].fill(0);
        }
    }
    drop(mask);
    let Some(image) = image::RgbaImage::from_raw(sw as u32, sh as u32, pixels) else { return PreparedPicture::Omit };
    // Reserve a conservative PNG bound before encoding, then settle to the actual size, so the
    // encoder cannot temporarily exceed the chart's preparation allowance.
    let reserve = sw.saturating_mul(sh).saturating_mul(4).saturating_add(sh * 6).saturating_add(1024);
    if prep_used.saturating_add(reserve) > budget {
        return PreparedPicture::Exceeded;
    }
    *prep_used = prep_used.saturating_add(reserve);
    let mut png = Vec::new();
    if image::DynamicImage::ImageRgba8(image).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_err() {
        *prep_used = prep_used.saturating_sub(reserve);
        return PreparedPicture::Omit;
    }
    if png.len() > reserve {
        if prep_used.saturating_add(png.len() - reserve) > budget {
            return PreparedPicture::Exceeded;
        }
        *prep_used = prep_used.saturating_add(png.len() - reserve);
    } else {
        *prep_used = prep_used.saturating_sub(reserve - png.len());
    }
    PreparedPicture::Ready(ExportBytes::Sanitized(png))
}

/// Test helper: prepare every payload without a budget and return the bytes.
#[cfg(test)]
fn export_pictures<'a>(prims: &'a [Prim]) -> Vec<(&'a std::sync::Arc<Vec<u8>>, &'a str, ExportBytes<'a>)> {
    let groups = collect_picture_groups(prims);
    let mut prep_used = 0usize;
    let mut out = Vec::new();
    for group in groups {
        if let PreparedPicture::Ready(bytes) = prepare_picture(&group, &mut prep_used, usize::MAX) {
            let mime = bytes.mime();
            out.push((group.data, mime, bytes));
        }
    }
    out
}

/// The `<svg>` element, or `None` as soon as it grows past `budget` bytes.
#[cfg(test)]
fn prims_svg_within(prims: &[Prim], w: f32, h: f32, style: &str, budget: usize, chart_index: usize) -> Option<String> {
    let mut prep_used = 0usize;
    prims_svg_within_with_prep(prims, w, h, style, budget, chart_index, &mut prep_used, budget)
}

#[allow(clippy::too_many_arguments)]
fn prims_svg_within_with_prep(
    prims: &[Prim],
    w: f32,
    h: f32,
    style: &str,
    budget: usize,
    chart_index: usize,
    prep_used: &mut usize,
    prep_budget: usize,
) -> Option<String> {
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"Helvetica,Arial,sans-serif\" style=\"{style}\">"
    );
    // A tiled picture fill repeats one payload across many primitives; encode each payload once
    // in `<defs>` so the base64 text does not multiply by the tile count and exhaust the page
    // budget. Tiles that share an allocation share the symbol. Payloads are prepared one at a
    // time within the remaining budget: no mask or decoded buffer is retained for the next one.
    let groups = collect_picture_groups(prims);
    let mut included = vec![false; groups.len()];
    let mut defs = String::new();
    for (gi, group) in groups.iter().enumerate() {
        let bytes = match prepare_picture(group, prep_used, prep_budget) {
            PreparedPicture::Exceeded => return None,
            PreparedPicture::Omit => continue,
            PreparedPicture::Ready(bytes) => bytes,
        };
        let prefix = format!(
            "<symbol id=\"chart-pic-{chart_index}-{gi}\" viewBox=\"0 0 1 1\" preserveAspectRatio=\"none\"><image width=\"1\" height=\"1\" preserveAspectRatio=\"none\" image-rendering=\"auto\" href=\"data:{};base64,",
            esc(bytes.mime())
        );
        let suffix = "\"/></symbol>";
        let b64_len = bytes.bytes().len().div_ceil(3).saturating_mul(4);
        if out.len().saturating_add(defs.len()).saturating_add(prefix.len()).saturating_add(b64_len).saturating_add(suffix.len()) > budget {
            return None;
        }
        let encoded = crate::io::base64_encode(bytes.bytes());
        defs.push_str(&prefix);
        defs.push_str(&encoded);
        defs.push_str(suffix);
        included[gi] = true;
    }
    if !defs.is_empty() {
        out.push_str("<defs>");
        out.push_str(&defs);
        out.push_str("</defs>");
    }
    for p in prims {
        if out.len() > budget {
            return None;
        }
        match p {
            Prim::Rect { x, y, w, h, fill, stroke, radius } => {
                let _ = write!(out, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", num(*x), num(*y), num(*w), num(*h));
                if *radius > 0.0 {
                    let _ = write!(out, " rx=\"{}\"", num(*radius));
                }
                paint(&mut out, *fill, *stroke);
                out.push_str("/>");
            }
            Prim::Line { pts, color, width, dash } => {
                let _ = write!(out, "<polyline points=\"{}\"", points(pts));
                paint(&mut out, None, Some((*color, *width)));
                if *dash {
                    out.push_str(" stroke-dasharray=\"3 2\"");
                }
                out.push_str("/>");
            }
            Prim::Polygon { pts, fill, stroke } => {
                let _ = write!(out, "<polygon points=\"{}\"", points(pts));
                paint(&mut out, Some(*fill), *stroke);
                out.push_str("/>");
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                let _ = write!(out, "<path d=\"{}\"", wedge_path(*cx, *cy, *r_outer, *r_inner, *a0, *a1));
                paint(&mut out, Some(*fill), *stroke);
                out.push_str("/>");
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                let _ = write!(out, "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"", num(*cx), num(*cy), num(*r));
                paint(&mut out, *fill, *stroke);
                out.push_str("/>");
            }
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip } => {
                if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || *w <= 0.0 || *h <= 0.0 || data.is_empty() {
                    continue;
                }
                let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
                if alpha <= 0.0 {
                    continue;
                }
                let Some(gi) = groups
                    .iter()
                    .position(|group| std::sync::Arc::ptr_eq(group.data, data) && group.mime == mime.as_str())
                    .filter(|&gi| included[gi])
                else {
                    continue;
                };
                let id = format!("chart-pic-{chart_index}-{gi}");
                let crop = source.and_then(full_crop);
                // A degenerate polygon would clip everything away; drop it as the chart crate does.
                let clip: Option<&[[f32; 2]]> =
                    clip.as_deref().filter(|pts| pts.len() >= 3 && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
                // A mirrored tile reverses its crop endpoints: draw the same source range
                // unmirrored and flip it about the box centre, the way the sampler reads it.
                let (mirror_x, mirror_y) = crop.map_or((false, false), |[l, t, r, b]| (r < l, b < t));
                // The full picture is scaled so that its crop lands on the box, then clipped
                // to the box: the part outside the crop is never shown.
                let (ix, iy, iw, ih) = match crop.map(|[l, t, r, b]| [l.min(r), t.min(b), l.max(r), b.max(t)]) {
                    Some([l, t, r, b]) => {
                        let (cw, ch) = (r - l, b - t);
                        (*x - l * *w / cw, *y - t * *h / ch, *w / cw, *h / ch)
                    }
                    None => (*x, *y, *w, *h),
                };
                let flip = match (mirror_x, mirror_y) {
                    (false, false) => None,
                    (true, false) => Some(format!("translate({}, 0) scale(-1, 1)", num(2.0 * (*x + *w / 2.0)))),
                    (false, true) => Some(format!("translate(0, {}) scale(1, -1)", num(2.0 * (*y + *h / 2.0)))),
                    (true, true) => Some(format!("translate({}, {}) scale(-1, -1)", num(2.0 * (*x + *w / 2.0)), num(2.0 * (*y + *h / 2.0)))),
                };
                let crop_id = crop.map(|c| image_clip_id(*x, *y, *w, *h, c));
                let poly_id = clip.map(|pts| image_poly_clip_id(*x, *y, *w, *h, crop, pts));
                if crop_id.is_some() || poly_id.is_some() {
                    out.push_str("<defs>");
                    if let Some(id) = &crop_id {
                        let _ = write!(
                            out,
                            "<clipPath id=\"{id}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath>",
                            num(*x),
                            num(*y),
                            num(*w),
                            num(*h)
                        );
                    }
                    if let (Some(id), Some(pts)) = (poly_id.as_ref(), clip) {
                        let _ = write!(out, "<clipPath id=\"{id}\"><polygon points=\"{}\" clip-rule=\"evenodd\"/></clipPath>", points(pts));
                    }
                    out.push_str("</defs>");
                }
                // A crop scales the picture beyond its box, so both clips are needed at once.
                // The polygon clip is stated in chart coordinates, so it stays on an untransformed
                // wrapper; the crop clip is the box itself, which the mirror flip maps onto
                // itself. SVG unions the shapes of one clipPath, so they cannot share one.
                if let Some(id) = &poly_id {
                    let _ = write!(out, "<g clip-path=\"url(#{id})\">");
                }
                let wrapped = crop_id.is_some() || flip.is_some();
                if wrapped {
                    out.push_str("<g");
                    if let Some(id) = &crop_id {
                        let _ = write!(out, " clip-path=\"url(#{id})\"");
                    }
                    if let Some(flip) = &flip {
                        let _ = write!(out, " transform=\"{flip}\"");
                    }
                    out.push('>');
                }
                let _ = write!(
                    out,
                    "<use href=\"#{id}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" opacity=\"{:.2}\"/>",
                    num(ix),
                    num(iy),
                    num(iw),
                    num(ih),
                    alpha
                );
                if wrapped {
                    out.push_str("</g>");
                }
                if poly_id.is_some() {
                    out.push_str("</g>");
                }
            }
            Prim::Text { x, y, text, size, color, bold, format, align, valign, rotation, .. } => {
                // Baseline offsets as in the PDF export.
                let dy = match valign {
                    VAlign::Top => size * 0.78,
                    VAlign::Middle => size * 0.35,
                    VAlign::Bottom => -size * 0.21,
                };
                let anchor = match align {
                    HAlign::Left => "start",
                    HAlign::Center => "middle",
                    HAlign::Right => "end",
                };
                let _ = write!(out, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"{anchor}\"", num(*x), num(y + dy), num(*size));
                if *bold {
                    out.push_str(" font-weight=\"bold\"");
                }
                if let Some(name) = &format.name {
                    let _ = write!(out, " font-family=\"{}, Helvetica, Arial, sans-serif\"", esc(name));
                }
                if format.italic.unwrap_or(false) {
                    out.push_str(" font-style=\"italic\"");
                }
                if rotation.is_finite() && *rotation != 0.0 {
                    let _ = write!(out, " transform=\"rotate({} {} {})\"", num(rotation.to_degrees()), num(*x), num(*y));
                }
                let _ = write!(out, " fill=\"{}\"{}>{}</text>", hex(*color), opacity("fill", *color), esc(text));
            }
        }
    }
    out.push_str("</svg>");
    (out.len() <= budget).then_some(out)
}

/// Fill and stroke attributes of an open shape element; the caller closes it.
fn paint(out: &mut String, fill: Option<Rgba>, stroke: Option<(Rgba, f32)>) {
    match fill {
        Some(c) => {
            let _ = write!(out, " fill=\"{}\"{}", hex(c), opacity("fill", c));
        }
        None => out.push_str(" fill=\"none\""),
    }
    if let Some((c, w)) = stroke {
        let _ = write!(out, " stroke=\"{}\" stroke-width=\"{}\"{}", hex(c), num(w), opacity("stroke", c));
    }
}

/// A pie or doughnut sector. Angles run clockwise from 12 o'clock, like the chart crate's.
fn wedge_path(cx: f32, cy: f32, r_outer: f32, r_inner: f32, a0: f32, a1: f32) -> String {
    let span = (a1 - a0).clamp(-std::f32::consts::TAU + 0.001, std::f32::consts::TAU - 0.001);
    let a1 = a0 + span;
    let at = |a: f32, r: f32| format!("{} {}", num(cx + r * a.sin()), num(cy - r * a.cos()));
    let large = u8::from(span.abs() > std::f32::consts::PI);
    let sweep = u8::from(span >= 0.0);
    let mut d = format!("M{} A{r} {r} 0 {large} {sweep} {}", at(a0, r_outer), at(a1, r_outer), r = num(r_outer));
    if r_inner > 0.0 {
        let _ = write!(d, " L{} A{r} {r} 0 {large} {} {} Z", at(a1, r_inner), 1 - sweep, at(a0, r_inner), r = num(r_inner));
    } else {
        let _ = write!(d, " L{} {} Z", num(cx), num(cy));
    }
    d
}

fn points(pts: &[[f32; 2]]) -> String {
    pts.iter().map(|p| format!("{},{}", num(p[0]), num(p[1]))).collect::<Vec<_>>().join(" ")
}

/// The source crop clamped to the picture, or `None` when it is the whole picture (or empty).
fn full_crop(source: [f32; 4]) -> Option<[f32; 4]> {
    if !source.iter().all(|v| v.is_finite()) {
        return None;
    }
    let c = source.map(|v| v.clamp(0.0, 1.0));
    // `picture_prims` admits any non-empty extent, including a mirrored tile's reversed
    // endpoints; matching that bound keeps fractional crops.
    ((c[2] - c[0]).abs() > 0.0 && (c[3] - c[1]).abs() > 0.0 && c != [0.0, 0.0, 1.0, 1.0]).then_some(c)
}

/// A clip id derived from the picture's box and crop: the same geometry on another chart yields
/// the same rectangle, so a repeated id never shows different pixels.
fn image_clip_id(x: f32, y: f32, w: f32, h: f32, crop: [f32; 4]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [x, y, w, h, crop[0], crop[1], crop[2], crop[3]] {
        hash ^= u64::from(v.to_bits());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("img-clip-{hash:016x}")
}

/// A clip id for a picture's mask polygon, mixed with its box and crop so two pictures with the
/// same geometry share an id and no other geometry does.
fn image_poly_clip_id(x: f32, y: f32, w: f32, h: f32, crop: Option<[f32; 4]>, clip: &[[f32; 2]]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    // A crop tag keeps a polygon id from colliding with a rectangle id of the same values.
    for v in [x, y, w, h, f32::NAN] {
        hash ^= u64::from(v.to_bits());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for v in crop.unwrap_or([0.0; 4]) {
        hash ^= u64::from(v.to_bits());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for p in clip {
        for v in *p {
            hash ^= u64::from(v.to_bits());
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("img-clip-{hash:016x}")
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn opacity(attr: &str, c: Rgba) -> String {
    if c[3] == 255 { String::new() } else { format!(" {attr}-opacity=\"{:.2}\"", f32::from(c[3]) / 255.0) }
}

/// A coordinate with two decimals; a non-finite value is 0 so the SVG stays well-formed.
fn num(v: f32) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded_png(w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba(pixel(x, y)));
            }
        }
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_fractional_picture_crop_is_kept() {
        assert_eq!(full_crop([0.0, 0.0, 0.0001, 0.5]), Some([0.0, 0.0, 0.0001, 0.5]));
        assert_eq!(full_crop([0.2, 0.2, 0.2, 0.8]), None, "a zero-width crop is still empty");
        assert_eq!(full_crop([0.0, 0.0, 1.0, 1.0]), None, "the whole picture needs no crop");
    }

    #[test]
    fn an_svg_past_its_byte_budget_is_left_out() {
        let rect = Prim::Rect { x: 1.0, y: 2.0, w: 3.0, h: 4.0, fill: Some([255, 0, 0, 255]), stroke: None, radius: 0.0 };
        let prims = vec![rect; 10_000];
        let full = prims_svg(&prims, 100.0, 50.0, "");
        assert!(full.len() > 100_000);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", full.len(), 0), Some(full.clone()));
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", full.len() - 1, 0), None);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", 1_000, 0), None);
    }

    #[test]
    fn every_primitive_becomes_an_svg_element() {
        let red = [255, 0, 0, 255];
        let prims = vec![
            Prim::Rect { x: 1.0, y: 2.0, w: 3.0, h: 4.0, fill: Some(red), stroke: None, radius: 0.0 },
            Prim::Line { pts: vec![[0.0, 0.0], [5.0, 5.5]], color: red, width: 1.0, dash: true },
            Prim::Polygon { pts: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], fill: red, stroke: Some(([0, 0, 0, 255], 1.0)) },
            Prim::Wedge { cx: 10.0, cy: 10.0, r_outer: 5.0, r_inner: 2.0, a0: 0.0, a1: 1.0, fill: red, stroke: None },
            Prim::Circle { cx: 1.0, cy: 1.0, r: 2.0, fill: Some([0, 0, 255, 128]), stroke: None },
            Prim::Text {
                role: "title".into(),
                format: Default::default(),
                x: 5.0,
                y: 6.0,
                text: "A<B".into(),
                size: 10.0,
                color: red,
                bold: true,
                align: HAlign::Center,
                valign: VAlign::Top,
                rotation: -1.5,
            },
        ];
        let svg = prims_svg(&prims, 100.0, 50.0, "left:1px");
        for part in [
            "<rect x=\"1\" y=\"2\" width=\"3\" height=\"4\" fill=\"#ff0000\"/>",
            "<polyline points=\"0,0 5,5.5\" fill=\"none\" stroke=\"#ff0000\" stroke-width=\"1\" stroke-dasharray=\"3 2\"/>",
            "<polygon ",
            "<path d=\"M10 5 A5 5 0 0 1 ",
            "fill-opacity=\"0.50\"",
            "text-anchor=\"middle\"",
            "font-weight=\"bold\"",
            "transform=\"rotate(-85.94 5 6)\"",
            ">A&lt;B</text>",
        ] {
            assert!(svg.contains(part), "{part} in {svg}");
        }
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>") && svg.contains("style=\"left:1px\""), "{svg}");
    }

    #[test]
    fn non_finite_numbers_do_not_break_the_markup() {
        let prims = [Prim::Circle { cx: f32::NAN, cy: f32::INFINITY, r: 1.0, fill: None, stroke: None }];
        assert!(prims_svg(&prims, 10.0, 10.0, "").contains("<circle cx=\"0\" cy=\"0\" r=\"1\" fill=\"none\"/>"));
    }

    #[test]
    fn a_full_circle_wedge_keeps_a_drawable_arc() {
        let d = wedge_path(0.0, 0.0, 10.0, 0.0, 0.0, std::f32::consts::TAU);
        assert!(d.contains("A10 10 0 1 1 ") && d.ends_with("L0 0 Z"), "{d}");
    }

    #[test]
    fn a_picture_prim_becomes_a_data_uri_image() {
        let bytes = b"chart-png-bytes".to_vec();
        let uri = format!("data:image/png;base64,{}", crate::io::base64_encode(&bytes));
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 30.0,
            h: 40.0,
            data: std::sync::Arc::new(bytes),
            mime: "image/png".into(),
            alpha: 0.4,
            source: None,
            clip: None,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("<use href=\"#chart-pic-0-0\" x=\"10\" y=\"20\" width=\"30\" height=\"40\""), "{svg}");
        assert!(svg.contains("preserveAspectRatio=\"none\""), "{svg}");
        assert!(svg.contains("image-rendering=\"auto\""), "{svg}");
        assert!(svg.contains(&format!("href=\"{uri}\"")), "{svg}");
        assert!(svg.contains("opacity=\"0.40\""), "{svg}");
        assert!(!svg.contains("clipPath"), "an uncropped picture needs no clip: {svg}");
    }

    #[test]
    fn a_full_source_tiff_is_reencoded_as_png() {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut tiff = Vec::new();
        image::DynamicImage::ImageRgba8(image).write_to(&mut std::io::Cursor::new(&mut tiff), image::ImageFormat::Tiff).expect("tiff");
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: std::sync::Arc::new(tiff),
            mime: "image/tiff".into(),
            alpha: 1.0,
            source: None,
            clip: None,
        };
        let exported = export_pictures(std::slice::from_ref(&prim));
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].1, "image/png");
        match &exported[0].2 {
            ExportBytes::Sanitized(png) => assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n"),
            ExportBytes::Original(..) => panic!("a TIFF cannot stay original"),
        }
    }
    #[test]
    fn a_cropped_picture_prim_is_scaled_and_clipped_to_its_box() {
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 20.0,
            data: std::sync::Arc::new(encoded_png(8, 4, |_, _| [255, 0, 0, 255])),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.25, 0.0, 0.75, 0.5]),
            clip: None,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("href=\"data:image/png;base64,"), "{svg}");
        // The crop is half the picture's width: the whole picture is twice the box wide and
        // starts half a box to the left, so the crop lands exactly on the box.
        assert!(svg.contains("<use href=\"#chart-pic-0-0\" x=\"-10\" y=\"20\" width=\"80\" height=\"40\""), "{svg}");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<rect x=\"10\" y=\"20\" width=\"40\" height=\"20\"/>"), "{svg}");
        assert!(svg.contains("clip-path=\"url(#img-clip-"), "{svg}");
    }

    #[test]
    fn a_clipped_picture_prim_is_masked_by_its_polygon() {
        let clip = vec![[10.0, 20.0], [50.0, 20.0], [10.0, 60.0]];
        let poly_id = image_poly_clip_id(10.0, 20.0, 40.0, 40.0, None, &clip);
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 40.0,
            data: std::sync::Arc::new(encoded_png(4, 4, |_, _| [255, 0, 0, 255])),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(clip),
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<polygon points=\"10,20 50,20 10,60\" clip-rule=\"evenodd\"/>"), "{svg}");
        assert!(svg.contains("<use href=\"#chart-pic-0-0\" x=\"10\" y=\"20\" width=\"40\" height=\"40\""), "{svg}");
        let group = format!("<g clip-path=\"url(#{poly_id})\">");
        let at = svg.find(&group).unwrap_or_else(|| panic!("the polygon clip wraps the picture in a group: {svg}"));
        let clipped = &svg[at..];
        assert!(clipped.contains("<use href=\"#chart-pic-0-0\""), "the use element sits inside the polygon clip group: {svg}");
        assert!(clipped.contains("</g>"), "{svg}");
        assert!(!svg.contains("transform="), "a clip without a crop keeps an untransformed wrapper: {svg}");
    }

    #[test]
    fn a_tiled_and_cropped_picture_intersects_its_box_with_its_clip_polygon() {
        // One tile of a tiled fill: the source crop scales the picture past the box, and the
        // clip polygon masks what the box already limits.
        let crop = [0.25, 0.0, 0.75, 0.5];
        let clip = vec![[10.0, 20.0], [50.0, 20.0], [30.0, 40.0]];
        let crop_id = image_clip_id(10.0, 20.0, 40.0, 20.0, crop);
        let poly_id = image_poly_clip_id(10.0, 20.0, 40.0, 20.0, Some(crop), &clip);
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 20.0,
            data: std::sync::Arc::new(encoded_png(8, 4, |_, _| [255, 0, 0, 255])),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some(crop),
            clip: Some(clip),
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert_eq!(svg.matches("<clipPath id=").count(), 2, "{svg}");
        assert!(svg.contains("<polygon points=\"10,20 50,20 30,40\" clip-rule=\"evenodd\"/>"), "{svg}");
        assert!(svg.contains("<use href=\"#chart-pic-0-0\" x=\"-10\" y=\"20\" width=\"80\" height=\"40\""), "{svg}");
        // The polygon clip is the outer untransformed group; the crop clip is the inner group
        // that wraps the scaled picture, so both clips intersect instead of unioning.
        let poly_group = format!("<g clip-path=\"url(#{poly_id})\">");
        let crop_group = format!("<g clip-path=\"url(#{crop_id})\">");
        let poly_at = svg.find(&poly_group).unwrap_or_else(|| panic!("the polygon clip is its own group: {svg}"));
        let crop_at = svg.find(&crop_group).unwrap_or_else(|| panic!("the crop clip is its own group: {svg}"));
        let use_at = svg.find("<use href=\"#chart-pic-0-0\"").unwrap_or_else(|| panic!("{svg}"));
        assert!(poly_at < crop_at && crop_at < use_at, "the polygon group wraps the crop group: {svg}");
        assert!(svg[use_at..].contains("</g></g>"), "both groups close after the picture: {svg}");
    }

    #[test]
    fn a_degenerate_clip_polygon_leaves_the_picture_unclipped() {
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: std::sync::Arc::new(b"png-bytes".to_vec()),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(vec![[0.0, 0.0], [1.0, 1.0]]),
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(!svg.contains("clipPath"), "two points mask nothing: {svg}");
    }

    #[test]
    fn tiles_sharing_a_picture_payload_encode_it_once() {
        let data = std::sync::Arc::new(b"shared-picture".to_vec());
        let tile =
            |x: f32| Prim::Image { x, y: 0.0, w: 10.0, h: 10.0, data: data.clone(), mime: "image/png".into(), alpha: 1.0, source: None, clip: None };
        let svg = prims_svg(&[tile(0.0), tile(10.0)], 100.0, 100.0, "");
        assert_eq!(svg.matches("image/png;base64,").count(), 1, "the payload is encoded once: {svg}");
        assert_eq!(svg.matches("<use href=\"#chart-pic-0-0\"").count(), 2, "both tiles reference it: {svg}");
    }

    #[test]
    fn cropped_and_clipped_pictures_ship_only_visible_pixels() {
        // 8x4: columns 0-3 red, columns 4-7 blue.
        let png = encoded_png(8, 4, |x, _| if x < 4 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
        let data = std::sync::Arc::new(png.clone());
        let cropped = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 20.0,
            h: 10.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.0, 0.0, 0.5, 1.0]),
            clip: None,
        };
        let exported = export_pictures(std::slice::from_ref(&cropped));
        assert_eq!(exported.len(), 1);
        let bytes = exported[0].2.bytes();
        assert_ne!(bytes, png.as_slice(), "the original bytes are not shipped whole");
        let img = image::load_from_memory(bytes).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (8, 4));
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(3, 3).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(4, 0).0, [0, 0, 0, 0], "the cropped-away blue half is zeroed");
        assert_eq!(img.get_pixel(7, 3).0, [0, 0, 0, 0]);

        // A triangle clip shows only the top-left part of the picture.
        let clip = vec![[0.0, 0.0], [20.0, 0.0], [0.0, 20.0]];
        let clipped = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 40.0,
            h: 40.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(clip),
        };
        let exported = export_pictures(std::slice::from_ref(&clipped));
        assert_eq!(exported.len(), 1);
        let bytes = exported[0].2.bytes();
        assert_ne!(bytes, png.as_slice(), "the clipped original is not shipped whole");
        let img = image::load_from_memory(bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255], "inside the clip keeps its pixel");
        assert_eq!(img.get_pixel(0, 1).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [255, 0, 0, 255], "a pixel the triangle edge crosses is kept even with its centre outside");
        assert_eq!(img.get_pixel(2, 1).0, [0, 0, 0, 0], "a pixel wholly outside the clip is zeroed");
        assert_eq!(img.get_pixel(0, 2).0, [0, 0, 0, 0]);
        assert_eq!(img.get_pixel(7, 0).0, [0, 0, 0, 0], "the hidden blue half is zeroed");

        // A mirrored crop keeps the same visible pixel set, flipped in the box.
        let mirrored = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 20.0,
            h: 10.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.5, 0.0, 0.0, 1.0]),
            clip: None,
        };
        let exported = export_pictures(std::slice::from_ref(&mirrored));
        let img = image::load_from_memory(exported[0].2.bytes()).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(3, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(7, 0).0, [0, 0, 0, 0]);
    }

    #[test]
    fn a_pixel_intersecting_the_clip_is_kept_when_its_center_is_outside() {
        // A 1x1 source stretched over the whole box: its single pixel maps to the box centre,
        // which lies outside this top strip, while the pixel itself overlaps the strip.
        let png = encoded_png(1, 1, |_, _| [255, 0, 0, 255]);
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 20.0,
            h: 20.0,
            data: std::sync::Arc::new(png),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(vec![[0.0, 0.0], [20.0, 0.0], [20.0, 4.0], [0.0, 4.0]]),
        };
        let svg = prims_svg(std::slice::from_ref(&prim), 20.0, 20.0, "");
        assert!(svg.contains("<symbol id=\"chart-pic-0-0\""), "the intersecting 1x1 picture is exported: {svg}");
        assert!(svg.contains("data:image/png;base64,"), "its payload is embedded: {svg}");
    }

    #[test]
    fn picture_preparation_beyond_the_byte_budget_is_refused_before_allocating() {
        // A 100x100 clipped picture costs 50 kB of mask + decoded pixels; its solid PNG is tiny,
        // so only the preparation charge makes a 2 kB page budget refuse it before allocating.
        let png = encoded_png(100, 100, |_, _| [255, 0, 0, 255]);
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
            data: std::sync::Arc::new(png),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.0, 0.0, 0.5, 1.0]),
            clip: None,
        };
        assert_eq!(prims_svg_within(std::slice::from_ref(&prim), 200.0, 200.0, "", 2_000, 0), None);
        assert!(prims_svg(std::slice::from_ref(&prim), 200.0, 200.0, "").contains("data:image/png;base64,"));
    }

    #[test]
    fn preparation_charges_carry_across_charts() {
        let png = encoded_png(100, 100, |_, _| [255, 0, 0, 255]);
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 200.0,
            data: std::sync::Arc::new(png),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.0, 0.0, 0.5, 1.0]),
            clip: None,
        };
        let mut fresh = 0;
        assert!(prims_svg_within_with_prep(std::slice::from_ref(&prim), 200.0, 200.0, "", 150_000, 0, &mut fresh, 150_000).is_some());
        let mut carried = 100_000;
        assert_eq!(
            prims_svg_within_with_prep(std::slice::from_ref(&prim), 200.0, 200.0, "", 150_000, 0, &mut carried, 150_000),
            None,
            "an earlier chart's preparation charge is carried into the page allowance"
        );
    }

    #[test]
    fn preparation_budget_is_independent_of_remaining_svg_bytes() {
        let png = encoded_png(20, 20, |_, _| [255, 0, 0, 255]);
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 40.0,
            h: 40.0,
            data: std::sync::Arc::new(png),
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.0, 0.0, 0.5, 1.0]),
            clip: None,
        };
        let mut prep = 20_000;
        assert!(
            prims_svg_within_with_prep(std::slice::from_ref(&prim), 40.0, 40.0, "", 21_000, 0, &mut prep, 100_000).is_some(),
            "preparation is bounded by its own allowance, not the reduced output budget"
        );
    }

    #[test]
    fn a_clipped_mask_scan_window_is_limited_to_the_clip_bounds() {
        let clip = vec![[0.0, 0.0], [2.0, 0.0], [0.0, 2.0]];
        let (window, work) = mask_scan_window(8, 4, 0.0, 0.0, 20.0, 10.0, None, Some(&clip));
        assert_eq!(window, (0, 2, 0, 2), "the scan window is the mapped clip bounds padded by one pixel and clipped to the crop");
        assert!(work < 32, "the scan does not walk the whole 8x4 source: {work}");
        let (window, work) = mask_scan_window(8, 4, 0.0, 0.0, 20.0, 10.0, None, None);
        assert_eq!(window, (0, 8, 0, 4));
        assert_eq!(work, 32, "an unclipped draw scans its crop window");
    }

    #[test]
    fn picture_mask_scan_work_is_charged_before_allocating() {
        let data = std::sync::Arc::new(encoded_png(8, 4, |_, _| [255, 0, 0, 255]));
        let group = PictureGroup {
            data: &data,
            mime: "image/png",
            full: false,
            draws: vec![PictureDraw { x: 0.0, y: 0.0, w: 20.0, h: 10.0, crop: Some([0.0, 0.0, 0.5, 1.0]), clip: None }],
        };
        let (window, scan_work) = mask_scan_window(8, 4, 0.0, 0.0, 20.0, 10.0, Some([0.0, 0.0, 0.5, 1.0]), None);
        assert_eq!(window, (0, 4, 0, 4));
        assert_eq!(scan_work, 16);
        let mut used = 0;
        assert!(matches!(prepare_picture(&group, &mut used, 160 + scan_work as usize - 1), PreparedPicture::Exceeded));
        assert_eq!(used, 0, "nothing is charged or allocated before the scan work is admitted");
        let mut used = 0;
        assert!(matches!(prepare_picture(&group, &mut used, usize::MAX), PreparedPicture::Ready(_)));
        assert!(used >= 160 + scan_work as usize, "the mask and scan work are charged: {used}");
    }

    #[test]
    fn an_image_past_the_byte_budget_is_refused_before_its_data_uri_is_built() {
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: std::sync::Arc::new(vec![0; 3_000]),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
        };
        assert_eq!(prims_svg_within(std::slice::from_ref(&prim), 10.0, 10.0, "", 1_000, 0), None);
        assert!(prims_svg(&[prim], 10.0, 10.0, "").contains("data:image/png;base64,"));
    }

    #[test]
    fn a_full_source_draw_drops_the_clipped_scans_of_its_group() {
        let data = std::sync::Arc::new(vec![0u8; 8]);
        let clipped = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: data.clone(),
            mime: "image/tiff".into(),
            alpha: 1.0,
            source: Some([0.0, 0.0, 0.5, 1.0]),
            clip: None,
        };
        let full = Prim::Image { x: 0.0, y: 0.0, w: 10.0, h: 10.0, data, mime: "image/tiff".into(), alpha: 1.0, source: None, clip: None };
        let prims = [clipped, full];
        let groups = collect_picture_groups(&prims);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].full);
        assert!(groups[0].draws.is_empty(), "a full-source group performs no mask scans");
    }

    #[test]
    fn svg_measures_styled_text_with_the_painted_family() {
        use gridcraft_chart::Measure;
        let styled = ChartTextFormat { name: Some("Courier".into()), ..Default::default() };
        let courier = HelveticaMeasure.text_width_styled("iiiiii", 10.0, false, &styled);
        let default = HelveticaMeasure.text_width_styled("iiiiii", 10.0, false, &ChartTextFormat::default());
        let explicit =
            gridcraft_pdf::text_width(gridcraft_pdf::Font::styled(gridcraft_pdf::Font::family_for("Courier"), false, false), 10.0, "iiiiii");
        assert!((courier - explicit).abs() < 1e-4, "Courier is measured with the family SVG paints: {courier} vs {explicit}");
        assert!((courier - default).abs() > 0.01 || default == 0.0, "a configured family differs from Helvetica's metrics");
    }
}
