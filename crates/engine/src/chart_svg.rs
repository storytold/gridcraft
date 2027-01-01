//! Charts as inline SVG for Save as Web Page: the chart crate's drawing primitives, text included.

use gridcraft_chart::{HAlign, Prim, Rgba, VAlign};
use gridcraft_model::{Chart, ChartEffects, ChartReflection, ChartShadow, Workbook};
use std::fmt::Write as _;

use crate::io::esc;

/// Widest or tallest chart written; larger anchors are clamped.
const MAX_SIDE: f32 = 16_384.0;

/// Most bytes of SVG written for the charts of one web page together. A chart past what is
/// left makes the export fail rather than grow without bound or be dropped without a word.
pub(crate) const MAX_PAGE_SVG_BYTES: usize = 64 * 1024 * 1024;

struct HelveticaMeasure;

impl gridcraft_chart::Measure for HelveticaMeasure {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
        self.text_width_font(text, size, bold, None)
    }
    fn text_width_font(&self, text: &str, size: f32, bold: bool, family: Option<&str>) -> f32 {
        let font = gridcraft_pdf::Font::styled(gridcraft_pdf::Font::family_for(family.unwrap_or("Helvetica")), bold, false);
        gridcraft_pdf::text_width(font, size, text)
    }
}

/// `chart` of sheet `sheet` as an `<svg>` element placed by `style`, `None` for a degenerate size,
/// or an error for an element longer than `budget` bytes. `key` prefixes every id in the element
/// (and every reference to it), so several charts in one HTML page cannot resolve each other's
/// symbols, clips, filters, masks or text.
pub(crate) fn chart_svg(wb: &Workbook, sheet: usize, chart: &Chart, style: &str, key: &str, budget: usize) -> crate::Result<Option<String>> {
    let (w, h) = (chart.anchor.width.min(MAX_SIDE), chart.anchor.height.min(MAX_SIDE));
    if !(w >= 1.0 && h >= 1.0) {
        return Ok(None);
    }
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let prims = gridcraft_chart::render(chart, &data, w, h, &HelveticaMeasure);
    match prims_svg_within(&prims, w, h, style, key, budget) {
        Some(svg) => Ok(Some(svg)),
        // Distinct from a degenerate chart: the caller decides whether to omit it.
        None => Err(crate::EngineError::Other(format!(
            "the charts would make the web page over {} MiB. Save as .xlsx or PDF instead.",
            MAX_PAGE_SVG_BYTES / (1024 * 1024)
        ))),
    }
}

#[cfg(test)]
fn prims_svg(prims: &[Prim], w: f32, h: f32, style: &str) -> String {
    prims_svg_within(prims, w, h, style, "", usize::MAX).unwrap_or_default()
}

/// The distinct picture payloads in `prims`, in first-use order, with an allocation-and-MIME
/// index for O(1) lookup. Tiles that share an allocation share one entry, so a patterned picture
/// fill is encoded once rather than once per tile.
type PictureIndex<'a> = std::collections::HashMap<(usize, &'a str), usize>;
type SharedPicture<'a> = (&'a std::sync::Arc<Vec<u8>>, &'a str);

fn shared_pictures<'a>(prims: &'a [Prim]) -> (Vec<SharedPicture<'a>>, PictureIndex<'a>) {
    let mut pictures: Vec<SharedPicture<'a>> = Vec::new();
    let mut index = PictureIndex::default();
    for p in prims {
        if let Prim::Image { data, mime, alpha, .. } = p
            && !data.is_empty()
            && alpha.is_finite()
            && *alpha > 0.0
        {
            let key = (std::sync::Arc::as_ptr(data) as usize, mime.as_str());
            if let std::collections::hash_map::Entry::Vacant(entry) = index.entry(key) {
                entry.insert(pictures.len());
                pictures.push((data, mime.as_str()));
            }
        }
    }
    (pictures, index)
}

#[cfg(test)]
thread_local! {
    /// How many TIFF payloads this thread converted. Each test runs on its own thread, so the
    /// counter of one test cannot disturb another's.
    static TIFF_CONVERSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Decode one TIFF picture within the chart picture limits and encode it as PNG for browsers
/// that cannot render TIFF data URIs.
fn tiff_to_png(data: &[u8]) -> Option<Vec<u8>> {
    #[cfg(test)]
    TIFF_CONVERSIONS.with(|count| count.set(count.get() + 1));
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Tiff);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(gridcraft_chart::MAX_PICTURE_DECODE_BYTES);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    if u64::from(image.width()).saturating_mul(u64::from(image.height())) > gridcraft_chart::MAX_PICTURE_PIXELS {
        return None;
    }
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

/// The `<svg>` element, or `None` as soon as it grows past `budget` bytes. Every generated id is
/// prefixed with `key` so a page holding several inline SVG charts keeps them distinct.
fn prims_svg_within(prims: &[Prim], w: f32, h: f32, style: &str, key: &str, budget: usize) -> Option<String> {
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"Helvetica,Arial,sans-serif\" style=\"{style}\">"
    );
    // A tiled picture fill repeats one payload across many primitives; encode each payload once
    // in `<defs>` so the base64 text does not multiply by the tile count and exhaust the page
    // budget. Tiles that share an allocation share the symbol.
    let (pictures, picture_index) = shared_pictures(prims);
    let ids: Vec<String> = (0..pictures.len()).map(|i| format!("{key}chart-pic-{i}")).collect();
    if !pictures.is_empty() {
        let mut defs = String::from("<defs>");
        for (i, (data, mime)) in pictures.iter().enumerate() {
            // Convert one picture at a time inside the budget-checked loop: a rejected payload
            // returns before later pictures are decoded and its temporary PNG is released once
            // its definition has been written.
            let converted = (*mime == "image/tiff" || *mime == "image/tif").then(|| tiff_to_png(data.as_slice())).flatten();
            let (payload, out_mime): (&[u8], &str) = match converted.as_deref() {
                Some(png) => (png, "image/png"),
                None => (data.as_slice(), *mime),
            };
            let b64_len = payload.len().div_ceil(3).saturating_mul(4);
            if out.len().saturating_add(defs.len()).saturating_add(b64_len) > budget {
                return None;
            }
            let _ = write!(
                defs,
                "<symbol id=\"{id}\" viewBox=\"0 0 1 1\" preserveAspectRatio=\"none\"><image width=\"1\" height=\"1\" preserveAspectRatio=\"none\" image-rendering=\"auto\" href=\"data:{};base64,{}\"/></symbol>",
                esc(out_mime),
                crate::io::base64_encode(payload),
                id = ids[i]
            );
        }
        defs.push_str("</defs>");
        out.push_str(&defs);
    }
    for (index, p) in prims.iter().enumerate() {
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
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip, fallback: _, fallback_clip: _, decorative: _ } => {
                if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || *w <= 0.0 || *h <= 0.0 || data.is_empty() {
                    continue;
                }
                let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
                if alpha <= 0.0 {
                    continue;
                }
                let Some(id) = picture_index.get(&(std::sync::Arc::as_ptr(data) as usize, mime.as_str())).map(|&i| &ids[i]) else {
                    continue;
                };
                let crop = source.and_then(full_crop);
                // A degenerate polygon would clip everything away; drop it as the chart crate does.
                let clip: Option<&[[f32; 2]]> =
                    clip.as_ref().map(|c| c.as_slice()).filter(|pts| pts.len() >= 3 && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
                // The full picture is scaled so that its crop lands on the box, then clipped
                // to the box: the part outside the crop is never shown.
                let (ix, iy, iw, ih) = match crop {
                    Some([l, t, r, b]) => {
                        let (cw, ch) = (r - l, b - t);
                        (*x - l * *w / cw, *y - t * *h / ch, *w / cw, *h / ch)
                    }
                    None => (*x, *y, *w, *h),
                };
                let crop_id = crop.map(|c| image_clip_id(key, *x, *y, *w, *h, c));
                let poly_id = clip.map(|pts| image_poly_clip_id(key, *x, *y, *w, *h, crop, pts));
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
                // SVG `use` coordinates also translate its `userSpaceOnUse` clip paths, so each
                // clip wraps the positioned element in an untransformed group: the clip stays in
                // chart coordinates. Nested groups intersect the box crop with the mask polygon
                // (SVG unions the shapes of one clipPath, which would let the box swallow it).
                let clips: Vec<&str> = [crop_id.as_deref(), poly_id.as_deref()].into_iter().flatten().collect();
                for clip_id in &clips {
                    let _ = write!(out, "<g clip-path=\"url(#{clip_id})\">");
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
                for _ in &clips {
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
                // Inner shadow, soft edge and blur are true SVG filters; the outer shadow and glow
                // arrive as pre-expanded text copies from the chart renderer. A reflection is a
                // mirrored `<use>` below the baseline with a fading mask.
                let fx_id = format!("{key}chart-text-fx-{index}");
                let text_id = format!("{key}chart-text-{index}");
                let filter = text_filter(&mut out, &format.effects, &fx_id, *rotation, *size, text, *align, *x, y + dy);
                let reflection = format.effects.reflection.as_ref();
                // The soft-edge mask already contains the text alpha; use the square root for
                // the source fill so the composite yields the requested opacity once.
                let soft_active = format.effects.soft_edge.as_ref().is_some_and(|soft| soft.radius > 0.0);
                let fill_opacity_color = if color[3] != 255 && soft_active {
                    let a = (((f32::from(color[3]) / 255.0).sqrt() * 255.0).round() as u8).max(1);
                    [color[0], color[1], color[2], a]
                } else {
                    *color
                };
                let rotated = rotation.is_finite() && *rotation != 0.0;
                let _ = write!(out, "<text");
                if reflection.is_some() {
                    let _ = write!(out, " id=\"{text_id}\"");
                }
                let _ = write!(out, " x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"{anchor}\"", num(*x), num(y + dy), num(*size));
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
                if filter {
                    let _ = write!(out, " filter=\"url(#{fx_id})\"");
                }
                let _ = write!(out, " fill=\"{}\"{}>{}</text>", hex(*color), opacity("fill", fill_opacity_color), esc(text));
                if let Some(reflection) = reflection {
                    let (source_id, rotate) = if rotated {
                        // A rotated text element already carries its rotation, so mirroring it
                        // would rotate the reflection's axis too. Define an unrotated source and
                        // apply the reflection in its local coordinates, then rotate the result
                        // around the original text pivot.
                        let src = format!("{text_id}-u");
                        write_reflection_source(
                            &mut out,
                            &src,
                            *x,
                            y + dy,
                            *size,
                            anchor,
                            *bold,
                            format,
                            filter,
                            &fx_id,
                            *color,
                            fill_opacity_color,
                            text,
                        );
                        (src, Some((rotation.to_degrees(), *x, *y)))
                    } else {
                        (text_id, None)
                    };
                    write_reflection(&mut out, &source_id, key, index, *y + dy, *size, reflection, rotate);
                }
            }
        }
    }
    out.push_str("</svg>");
    (out.len() <= budget).then_some(out)
}

/// The Gaussian σ for a DrawingML blur/soft-edge radius (the radius is two standard deviations).
fn text_sigma(radius: f32) -> f32 {
    (radius * 0.5).max(0.0)
}

/// The shadow offset, honouring `align` and `rotateWithShape`, in chart points.
fn shadow_xy(shadow: &ChartShadow, rotation: f32) -> (f32, f32) {
    let distance = shadow.distance.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
    let align = shadow.align.as_deref().map(|a| a.to_ascii_lowercase()).and_then(|a| match a.as_str() {
        "l" => Some(180.0),
        "t" => Some(270.0),
        "r" => Some(0.0),
        "b" => Some(90.0),
        "tl" => Some(225.0),
        "tr" => Some(315.0),
        "bl" => Some(135.0),
        "br" => Some(45.0),
        _ => None,
    });
    let degrees = align.unwrap_or_else(|| shadow.direction.filter(|v| v.is_finite()).unwrap_or(0.0));
    let rotation = if shadow.rotate_with_shape.unwrap_or(true) { rotation } else { 0.0 };
    let angle = degrees.to_radians() + rotation;
    (distance * angle.cos(), distance * angle.sin())
}

/// Emits `<defs>` with true SVG filters for the text effects the renderer does not pre-expand
/// (inner shadow, soft edge, blur). Returns whether the `<text>` element should reference one.
/// An inner shadow of an SVG text element runs in the element's rotated user space. When the
/// shadow does not rotate with the shape, undo the text rotation so its offset stays in chart space.
fn text_shadow_xy(shadow: &ChartShadow, text_rotation: f32) -> (f32, f32) {
    let (dx, dy) = shadow_xy(shadow, 0.0);
    if shadow.rotate_with_shape.unwrap_or(true) || text_rotation == 0.0 {
        return (dx, dy);
    }
    let (sin, cos) = (-text_rotation).sin_cos();
    (dx * cos - dy * sin, dx * sin + dy * cos)
}

#[allow(clippy::too_many_arguments)]
fn text_filter(
    out: &mut String,
    effects: &ChartEffects,
    id: &str,
    text_rotation: f32,
    size: f32,
    text: &str,
    align: HAlign,
    x: f32,
    baseline: f32,
) -> bool {
    let inner = effects.inner_shadow.as_ref().filter(|s| {
        let (dx, dy) = shadow_xy(s, 0.0);
        let blur = s.blur.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
        dx != 0.0 || dy != 0.0 || blur > 0.0
    });
    let soft = effects.soft_edge.as_ref().filter(|s| s.radius > 0.0);
    let blur = effects.blur.as_ref().filter(|b| b.radius > 0.0);
    if inner.is_none() && soft.is_none() && blur.is_none() {
        return false;
    }
    // Size the filter region in user space from the text's own bounds plus three sigma of the
    // largest blur, so a narrow string with a large radius is not clipped by a percentage cap of
    // its glyph box.
    let sigma = blur
        .map(|b| text_sigma(b.radius))
        .unwrap_or(0.0)
        .max(soft.map(|s| text_sigma(s.radius)).unwrap_or(0.0))
        .max(inner.map(|s| text_sigma(s.blur.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0))).unwrap_or(0.0));
    let margin = 3.0 * sigma + 2.0;
    let est_width = text.chars().count().max(1) as f32 * size * 0.75 + size.max(1.0);
    let (left, right) = match align {
        HAlign::Left => (x, x + est_width),
        HAlign::Center => (x - est_width / 2.0, x + est_width / 2.0),
        HAlign::Right => (x - est_width, x),
    };
    let rx = left - margin;
    let ry = baseline - size * 1.15 - margin;
    let rw = (right - left) + 2.0 * margin;
    let rh = size * 1.5 + 2.0 * margin;
    let _ = write!(
        out,
        "<defs><filter id=\"{id}\" filterUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" color-interpolation-filters=\"sRGB\">",
        num(rx),
        num(ry),
        num(rw),
        num(rh)
    );
    // The UI blurs the glyph first, then applies the soft edge to the blurred coverage.
    if let Some(blur) = blur {
        let _ = write!(
            out,
            "<feGaussianBlur in=\"SourceGraphic\" stdDeviation=\"{}\" result=\"blur-text\"/><feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{}\" result=\"blur-a\"/>",
            num(text_sigma(blur.radius)),
            num(text_sigma(blur.radius))
        );
    }
    if let Some(soft) = soft {
        let input = if blur.is_some() { "blur-text" } else { "SourceGraphic" };
        let _ = write!(
            out,
            "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{}\" result=\"soft-a\"/><feComposite in=\"{input}\" in2=\"soft-a\" operator=\"in\" result=\"soft-text\"/>",
            num(text_sigma(soft.radius))
        );
    }
    // An inner shadow is the source alpha minus a shifted, blurred copy, filled with the shadow
    // colour and clipped to the glyph interior.
    if let Some(inner) = inner {
        let (dx, dy) = text_shadow_xy(inner, text_rotation);
        let radius = inner.blur.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
        let color = inner.color.unwrap_or([0, 0, 0, 255]);
        // The shadow's explicit opacity and its colour's own alpha both apply.
        let alpha = (inner.alpha.unwrap_or(100).min(100) as f32 / 100.0) * (color[3] as f32 / 255.0);
        let _ = write!(
            out,
            "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{}\" result=\"ish-a\"/><feOffset in=\"ish-a\" dx=\"{}\" dy=\"{}\" result=\"ish-off\"/><feComposite in=\"SourceAlpha\" in2=\"ish-off\" operator=\"out\" result=\"ish-cut\"/><feFlood flood-color=\"{}\" flood-opacity=\"{:.2}\" result=\"ish-color\"/><feComposite in=\"ish-color\" in2=\"ish-cut\" operator=\"in\" result=\"ish\"/>",
            num(text_sigma(radius)),
            num(dx),
            num(dy),
            hex(color),
            alpha
        );
    }
    out.push_str("<feMerge>");
    if soft.is_some() {
        out.push_str("<feMergeNode in=\"soft-text\"/>");
    } else if blur.is_some() {
        out.push_str("<feMergeNode in=\"blur-text\"/>");
    } else {
        out.push_str("<feMergeNode in=\"SourceGraphic\"/>");
    }
    // The inner shadow is painted over the text layer, not hidden beneath it.
    if inner.is_some() {
        out.push_str("<feMergeNode in=\"ish\"/>");
    }
    out.push_str("</feMerge></filter></defs>");
    true
}

/// Emits the hidden unrotated text referenced by a rotated reflection.
#[allow(clippy::too_many_arguments)]
fn write_reflection_source(
    out: &mut String,
    src: &str,
    x: f32,
    y: f32,
    size: f32,
    anchor: &str,
    bold: bool,
    format: &gridcraft_model::ChartTextFormat,
    filter: bool,
    fx_id: &str,
    color: Rgba,
    fill_opacity_color: Rgba,
    text: &str,
) {
    let _ = write!(out, "<defs><text id=\"{src}\" x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"{anchor}\"", num(x), num(y), num(size));
    if bold {
        out.push_str(" font-weight=\"bold\"");
    }
    if let Some(name) = &format.name {
        let _ = write!(out, " font-family=\"{}, Helvetica, Arial, sans-serif\"", esc(name));
    }
    if format.italic.unwrap_or(false) {
        out.push_str(" font-style=\"italic\"");
    }
    if filter {
        let _ = write!(out, " filter=\"url(#{fx_id})\"");
    }
    let _ = write!(out, " fill=\"{}\"{}>{}</text></defs>", hex(color), opacity("fill", fill_opacity_color), esc(text));
}

/// Emits the mirrored, fading `<use>` below a text baseline for `a:reflection`.
#[allow(clippy::too_many_arguments)]
fn write_reflection(
    out: &mut String,
    text_id: &str,
    key: &str,
    index: usize,
    baseline: f32,
    size: f32,
    reflection: &ChartReflection,
    rotation: Option<(f32, f32, f32)>,
) {
    let size_y = reflection.size_y.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 });
    let distance = reflection.distance.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
    let height = (size * size_y + distance).max(0.0);
    if height <= 0.0 {
        return;
    }
    let start = reflection.start_alpha.unwrap_or(100).min(100) as f32 / 100.0;
    let end = reflection.end_alpha.unwrap_or(0).min(100) as f32 / 100.0;
    let start_pos = reflection.start_pos.map_or(0.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 0.0 });
    let end_pos = reflection.end_pos.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 });
    let gradient = format!("{key}chart-reflect-g-{index}");
    let mask = format!("{key}chart-reflect-m-{index}");
    let blur = format!("{key}chart-reflect-b-{index}");
    let _ = write!(
        out,
        "<defs><linearGradient id=\"{gradient}\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"{start_pos:.2}\" stop-color=\"#fff\" stop-opacity=\"{start:.2}\"/><stop offset=\"{end_pos:.2}\" stop-color=\"#fff\" stop-opacity=\"{end:.2}\"/></linearGradient><mask id=\"{mask}\" maskUnits=\"userSpaceOnUse\"><rect x=\"-1e5\" y=\"{}\" width=\"2e5\" height=\"{}\" fill=\"url(#{gradient})\"/></mask>",
        num(baseline + distance),
        num(height)
    );
    if let Some(radius) = reflection.blur.filter(|v| v.is_finite()).filter(|v| *v > 0.0) {
        let sigma = text_sigma(radius);
        let pad = if size > 0.0 { (3.0 * sigma / size).clamp(0.1, 4.0) * 100.0 } else { 60.0 };
        let full = 100.0 + 2.0 * pad;
        let _ = write!(
            out,
            "<filter id=\"{blur}\" x=\"-{pad:.0}%\" y=\"-{pad:.0}%\" width=\"{full:.0}%\" height=\"{full:.0}%\"><feGaussianBlur stdDeviation=\"{}\"/></filter>",
            num(sigma)
        );
        out.push_str("</defs>");
    } else {
        out.push_str("</defs>");
    }
    // Mirror around the baseline and compress the mirror by `size_y`; the mask stays in the
    // same user space and starts below the glyph by `distance`. Rotated text reflects in its
    // local coordinates and then rotates around the original pivot.
    let rotate = rotation.map(|(angle, x, y)| format!("rotate({} {} {}) ", num(angle), num(x), num(y))).unwrap_or_default();
    let _ = write!(
        out,
        "<use href=\"#{text_id}\" transform=\"{rotate}translate(0 {}) scale(1 {})\" mask=\"url(#{mask})\"",
        num(baseline * (1.0 + size_y)),
        num(-size_y)
    );
    if reflection.blur.filter(|v| v.is_finite()).unwrap_or(0.0) > 0.0 {
        let _ = write!(out, " filter=\"url(#{blur})\"");
    }
    out.push_str("/>");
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
    let (l, t, r, b) = (c[0].min(c[2]), c[1].min(c[3]), c[0].max(c[2]), c[1].max(c[3]));
    (r - l > 1e-4 && b - t > 1e-4 && [l, t, r, b] != [0.0, 0.0, 1.0, 1.0]).then_some([l, t, r, b])
}

/// A clip id derived from the picture's box and crop: the same geometry on another chart yields
/// the same rectangle, so a repeated id never shows different pixels.
fn image_clip_id(key: &str, x: f32, y: f32, w: f32, h: f32, crop: [f32; 4]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [x, y, w, h, crop[0], crop[1], crop[2], crop[3]] {
        hash ^= u64::from(v.to_bits());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{key}img-clip-{hash:016x}")
}

/// A clip id for a picture's mask polygon, mixed with its box and crop so two pictures with the
/// same geometry share an id and no other geometry does.
fn image_poly_clip_id(key: &str, x: f32, y: f32, w: f32, h: f32, crop: Option<[f32; 4]>, clip: &[[f32; 2]]) -> String {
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
    format!("{key}img-clip-{hash:016x}")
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

    #[test]
    fn an_svg_past_its_byte_budget_is_left_out() {
        let rect = Prim::Rect { x: 1.0, y: 2.0, w: 3.0, h: 4.0, fill: Some([255, 0, 0, 255]), stroke: None, radius: 0.0 };
        let prims = vec![rect; 10_000];
        let full = prims_svg(&prims, 100.0, 50.0, "");
        assert!(full.len() > 100_000);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", "", full.len()), Some(full.clone()));
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", "", full.len() - 1), None);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", "", 1_000), None);
    }

    #[test]
    fn a_rotated_reflection_mirrors_unrotated_text_then_rotates_it() {
        let mut format = gridcraft_model::ChartTextFormat::default();
        format.effects.reflection = Some(ChartReflection { size_y: Some(50.0), distance: Some(2.0), ..Default::default() });
        let prims = vec![Prim::Text {
            role: "title".into(),
            format: Box::new(format),
            x: 20.0,
            y: 10.0,
            text: "Rot".into(),
            size: 12.0,
            color: [255, 0, 0, 255],
            bold: false,
            align: HAlign::Left,
            valign: VAlign::Top,
            rotation: 0.5,
        }];
        let svg = prims_svg(&prims, 100.0, 100.0, "");
        let id_start = svg.find("-u\"").expect("unrotated source id");
        let id_begin = svg[..id_start].rfind("id=\"").expect("id attribute") + 4;
        let source_id = &svg[id_begin..id_start + 2];
        let use_href = format!("href=\"#{source_id}\" transform=\"rotate(");
        assert!(svg.contains(&use_href), "the reflection references the unrotated source and rotates it: {svg}");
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
    fn tiff_picture_payloads_are_converted_to_png_once() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])));
        let mut tiff = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut tiff), image::ImageFormat::Tiff).unwrap();
        let data = std::sync::Arc::new(tiff);
        let image_prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: data.clone(),
            mime: "image/tiff".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[image_prim.clone(), image_prim], 100.0, 100.0, "");
        assert!(svg.contains("data:image/png;base64,"), "the TIFF payload is emitted as PNG: {svg}");
        assert!(!svg.contains("data:image/tiff"), "no TIFF data URI is emitted");
        assert_eq!(svg.matches("<symbol id=\"chart-pic-0\"").count(), 1, "shared TIFF payload is converted once");
    }

    #[test]
    fn over_budget_tiff_export_stops_before_converting_later_pictures() {
        let mut tiffs = Vec::new();
        for shade in [[255u8, 0, 0, 255], [0, 255, 0, 255]] {
            let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba(shade)));
            let mut bytes = Vec::new();
            image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Tiff).unwrap();
            tiffs.push(std::sync::Arc::new(bytes));
        }
        let prim = |data: &std::sync::Arc<Vec<u8>>| Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: data.clone(),
            mime: "image/tiff".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let prims = [prim(&tiffs[0]), prim(&tiffs[1])];
        TIFF_CONVERSIONS.with(|count| count.set(0));
        assert!(prims_svg_within(&prims, 100.0, 100.0, "", "chart-", 64).is_none(), "the budget rejects the first picture");
        assert_eq!(
            TIFF_CONVERSIONS.with(|count| count.get()),
            1,
            "the over-budget first picture stops the loop before the later picture is converted"
        );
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
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"10\" y=\"20\" width=\"30\" height=\"40\""), "{svg}");
        assert!(svg.contains("preserveAspectRatio=\"none\""), "{svg}");
        assert!(svg.contains("image-rendering=\"auto\""), "{svg}");
        assert!(svg.contains(&format!("href=\"{uri}\"")), "{svg}");
        assert!(svg.contains("opacity=\"0.40\""), "{svg}");
        assert!(!svg.contains("clipPath"), "an uncropped picture needs no clip: {svg}");
    }

    #[test]
    fn a_cropped_picture_prim_is_scaled_and_clipped_to_its_box() {
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 20.0,
            data: std::sync::Arc::new(b"jpeg-bytes".to_vec()),
            mime: "image/jpeg".into(),
            alpha: 1.0,
            source: Some([0.25, 0.0, 0.75, 0.5]),
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("href=\"data:image/jpeg;base64,"), "{svg}");
        // The crop is half the picture's width: the whole picture is twice the box wide and
        // starts half a box to the left, so the crop lands exactly on the box.
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"-10\" y=\"20\" width=\"80\" height=\"40\""), "{svg}");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<rect x=\"10\" y=\"20\" width=\"40\" height=\"20\"/>"), "{svg}");
        // The clip wraps the positioned element in an untransformed group, so its coordinates
        // stay in chart space rather than moving with the use element.
        assert!(svg.contains("<g clip-path=\"url(#img-clip-"), "{svg}");
        let use_at = svg.find("<use ").unwrap();
        let use_tag = &svg[use_at..use_at + svg[use_at..].find("/>").unwrap()];
        assert!(!use_tag.contains("clip-path"), "the clip is on the group, not the positioned use: {use_tag}");
    }

    #[test]
    fn a_clipped_picture_prim_is_masked_by_its_polygon() {
        let clip = vec![[10.0, 20.0], [50.0, 20.0], [10.0, 60.0]];
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 40.0,
            data: std::sync::Arc::new(b"png-bytes".to_vec()),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(std::sync::Arc::new(clip)),
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<polygon points=\"10,20 50,20 10,60\" clip-rule=\"evenodd\"/>"), "{svg}");
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"10\" y=\"20\" width=\"40\" height=\"40\""), "{svg}");
        // Polygon-only images also clip through an untransformed group around the positioned use.
        assert!(svg.contains("<g clip-path=\"url(#img-clip-"), "{svg}");
        let use_at = svg.find("<use ").unwrap();
        let use_tag = &svg[use_at..use_at + svg[use_at..].find("/>").unwrap()];
        assert!(!use_tag.contains("clip-path"), "the polygon clip is on the group, not the use: {use_tag}");
    }

    #[test]
    fn a_tiled_and_cropped_picture_intersects_its_box_with_its_clip_polygon() {
        // One tile of a tiled fill: the source crop scales the picture past the box, and the
        // clip polygon masks what the box already limits.
        let prim = Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 40.0,
            h: 20.0,
            data: std::sync::Arc::new(b"jpeg-bytes".to_vec()),
            mime: "image/jpeg".into(),
            alpha: 1.0,
            source: Some([0.25, 0.0, 0.75, 0.5]),
            clip: Some(std::sync::Arc::new(vec![[10.0, 20.0], [50.0, 20.0], [30.0, 40.0]])),
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert_eq!(svg.matches("<clipPath id=").count(), 2, "{svg}");
        assert_eq!(svg.matches("<g clip-path=\"url(#img-clip-").count(), 2, "both clips become nested groups: {svg}");
        assert_eq!(svg.matches("</g>").count(), 2, "{svg}");
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"-10\" y=\"20\" width=\"80\" height=\"40\""), "{svg}");
        assert!(svg.contains("<polygon points=\"10,20 50,20 30,40\" clip-rule=\"evenodd\"/>"), "{svg}");
        // Both groups wrap the positioned use: the crop box and the mask polygon intersect.
        let use_at = svg.find("<use ").unwrap();
        assert_eq!(svg[..use_at].matches("<g clip-path=").count(), 2, "both clip groups precede the use: {svg}");
        let end = use_at + svg[use_at..].find("/>").unwrap();
        let use_tag = &svg[use_at..end];
        assert!(!use_tag.contains("clip-path"), "the use carries no clip of its own: {use_tag}");
        assert!(svg[end..].starts_with("/></g></g>"), "both groups close after the use: {svg}");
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
            clip: Some(std::sync::Arc::new(vec![[0.0, 0.0], [1.0, 1.0]])),
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(!svg.contains("clipPath"), "two points mask nothing: {svg}");
    }

    #[test]
    fn tiles_sharing_a_picture_payload_encode_it_once() {
        let data = std::sync::Arc::new(b"shared-picture".to_vec());
        let tile = |x: f32| Prim::Image {
            x,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let svg = prims_svg(&[tile(0.0), tile(10.0)], 100.0, 100.0, "");
        assert_eq!(svg.matches("image/png;base64,").count(), 1, "the payload is encoded once: {svg}");
        assert_eq!(svg.matches("<use href=\"#chart-pic-0\"").count(), 2, "both tiles reference it: {svg}");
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
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        assert_eq!(prims_svg_within(std::slice::from_ref(&prim), 10.0, 10.0, "", "", 1_000), None);
        assert!(prims_svg(&[prim], 10.0, 10.0, "").contains("data:image/png;base64,"));
    }

    fn effect_text(effects: ChartEffects) -> Prim {
        Prim::Text {
            role: "title".into(),
            format: Box::new(gridcraft_model::ChartTextFormat { effects, ..Default::default() }),
            x: 5.0,
            y: 20.0,
            text: "Effects".into(),
            size: 12.0,
            color: [0, 0, 0, 255],
            bold: false,
            align: HAlign::Center,
            valign: VAlign::Top,
            rotation: 0.0,
        }
    }

    #[test]
    fn inner_shadow_opacity_combines_with_the_colour_alpha_and_clips_the_glyph() {
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 128]),
                alpha: Some(50),
                distance: Some(1.0),
                direction: Some(0.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut out = String::new();
        assert!(text_filter(&mut out, &effects, "fx", 0.0, 12.0, "Effects", HAlign::Center, 50.0, 20.0));
        assert!(out.contains("flood-opacity=\"0.25\""), "50% × 50% colour alpha: {out}");
        assert!(out.contains("in=\"SourceAlpha\" in2=\"ish-off\" operator=\"out\""), "the shifted copy is subtracted from the glyph: {out}");
    }

    #[test]
    fn inner_shadow_keeps_chart_space_offset_when_it_does_not_rotate_with_the_text() {
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow {
                color: Some([0, 0, 0, 255]),
                distance: Some(2.0),
                direction: Some(0.0),
                rotate_with_shape: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut out = String::new();
        assert!(text_filter(&mut out, &effects, "fx", std::f32::consts::FRAC_PI_2, 12.0, "Title", HAlign::Center, 50.0, 20.0));
        assert!(out.contains("dy=\"-2\""), "offset is unrotated into chart space: {out}");
    }

    #[test]
    fn a_large_blur_radius_gets_a_matching_filter_region() {
        let effects = ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 40.0 }), ..Default::default() };
        let mut out = String::new();
        // A one-character title: the old 400% cap of its ~9pt box gave only ~12pt of padding for a
        // sigma of 20pt (60pt of 3σ reach). The user-space region must carry the full 3σ margin.
        assert!(text_filter(&mut out, &effects, "fx", 0.0, 12.0, "I", HAlign::Center, 100.0, 50.0));
        assert!(out.contains("filterUnits=\"userSpaceOnUse\""), "region is sized in user space: {out}");
        let attr = |name: &str| {
            let pat = format!("{name}=\"");
            let start = out.find(&pat).expect("filter attribute") + pat.len();
            let end = out[start..].find('"').expect("closing quote");
            out[start..start + end].parse::<f32>().expect("numeric attribute")
        };
        assert!(attr("width") >= 2.0 * 60.0, "narrow text with sigma 20 gets at least 3σ padding on each side: {out}");
        assert!(attr("height") >= 2.0 * 60.0, "vertical padding covers 3σ too: {out}");
        assert!(out.contains("stdDeviation=\"20\""), "{out}");
    }

    #[test]
    fn text_inner_shadow_soft_edge_and_blur_become_svg_filters() {
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow {
                color: Some([255, 0, 0, 255]),
                alpha: Some(60),
                distance: Some(2.0),
                direction: Some(90.0),
                blur: Some(3.0),
                ..Default::default()
            }),
            soft_edge: Some(gridcraft_model::ChartSoftEdge { radius: 4.0 }),
            ..Default::default()
        };
        let svg = prims_svg(&[effect_text(effects)], 100.0, 50.0, "");
        for part in ["<filter id=\"chart-text-fx-0\"", "feGaussianBlur", "feComposite", "feFlood", "feMerge", "filter=\"url(#chart-text-fx-0)\""] {
            assert!(svg.contains(part), "missing {part}: {svg}");
        }

        let blurred = ChartEffects { blur: Some(gridcraft_model::ChartBlur { radius: 5.0 }), ..Default::default() };
        let svg = prims_svg(&[effect_text(blurred)], 100.0, 50.0, "");
        assert!(svg.contains("feGaussianBlur in=\"SourceGraphic\" stdDeviation=\"2.5\""), "{svg}");
    }

    #[test]
    fn each_chart_gets_its_own_svg_ids() {
        let data = std::sync::Arc::new(b"png-bytes".to_vec());
        let picture = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            data,
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let effects = ChartEffects {
            inner_shadow: Some(ChartShadow { color: Some([255, 0, 0, 255]), distance: Some(1.0), direction: Some(0.0), ..Default::default() }),
            reflection: Some(ChartReflection {
                distance: Some(2.0),
                size_y: Some(50.0),
                start_alpha: Some(80),
                end_alpha: Some(10),
                start_pos: Some(25.0),
                end_pos: Some(75.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let first_parts = [picture.clone(), effect_text(effects.clone())];
        let first = prims_svg_within(&first_parts, 100.0, 50.0, "", "chart0-", usize::MAX).expect("first svg");
        let second_parts = [picture, effect_text(effects)];
        let second = prims_svg_within(&second_parts, 100.0, 50.0, "", "chart1-", usize::MAX).expect("second svg");
        assert!(first.contains("<symbol id=\"chart0-chart-pic-0\"") && first.contains("<use href=\"#chart0-chart-pic-0\""), "{first}");
        assert!(first.contains("<filter id=\"chart0-chart-text-fx-1\"") && first.contains("filter=\"url(#chart0-chart-text-fx-1)\""), "{first}");
        assert!(first.contains("<text id=\"chart0-chart-text-1\"") && first.contains("<use href=\"#chart0-chart-text-1\""), "{first}");
        assert!(first.contains("<mask id=\"chart0-chart-reflect-m-1\"") && first.contains("mask=\"url(#chart0-chart-reflect-m-1)\""), "{first}");
        assert!(second.contains("<symbol id=\"chart1-chart-pic-0\"") && second.contains("<use href=\"#chart1-chart-pic-0\""), "{second}");
        assert!(second.contains("<mask id=\"chart1-chart-reflect-m-1\"") && second.contains("mask=\"url(#chart1-chart-reflect-m-1)\""), "{second}");
        assert!(!second.contains("chart0-"), "no reference leaks into the other chart: {second}");
    }

    #[test]
    fn text_reflection_is_a_mirrored_use_with_a_fading_mask() {
        let effects = ChartEffects {
            reflection: Some(ChartReflection {
                distance: Some(2.0),
                size_y: Some(50.0),
                start_alpha: Some(80),
                end_alpha: Some(10),
                start_pos: Some(25.0),
                end_pos: Some(75.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let svg = prims_svg(&[effect_text(effects)], 100.0, 50.0, "");
        for part in [
            "<text id=\"chart-text-0\"",
            "scale(1 -0.5)",
            "mask=\"url(#chart-reflect-m-0)\"",
            "stop-opacity=\"0.80\"",
            "stop-opacity=\"0.10\"",
            "offset=\"0.25\"",
            "offset=\"0.75\"",
        ] {
            assert!(svg.contains(part), "missing {part}: {svg}");
        }
    }
}
