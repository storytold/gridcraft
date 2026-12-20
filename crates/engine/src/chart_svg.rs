//! Charts as inline SVG for Save as Web Page: the chart crate's drawing primitives, text included.

use std::fmt::Write as _;

use gridcraft_chart::{HAlign, LinearTextGradient, Prim, Rgba, VAlign};
use gridcraft_model::{Chart, Workbook};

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
}

/// `chart` of sheet `sheet` as an `<svg>` element placed by `style`, `None` for a degenerate size,
/// or an error for an element longer than `budget` bytes.
pub(crate) fn chart_svg(wb: &Workbook, sheet: usize, chart: &Chart, style: &str, budget: usize) -> crate::Result<Option<String>> {
    let (w, h) = (chart.anchor.width.min(MAX_SIDE), chart.anchor.height.min(MAX_SIDE));
    if !(w >= 1.0 && h >= 1.0) {
        return Ok(None);
    }
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let prims = gridcraft_chart::render(chart, &data, w, h, &HelveticaMeasure);
    match prims_svg_within(&prims, w, h, style, budget, &format!("{}-", chart.id)) {
        Some(svg) => Ok(Some(svg)),
        None => Err(crate::EngineError::Other(format!(
            "the charts would make the web page over {} MiB. Save as .xlsx or PDF instead.",
            MAX_PAGE_SVG_BYTES / (1024 * 1024)
        ))),
    }
}

#[cfg(test)]
fn prims_svg(prims: &[Prim], w: f32, h: f32, style: &str) -> String {
    prims_svg_within(prims, w, h, style, usize::MAX, "").unwrap_or_default()
}

/// The distinct picture payloads in `prims`, in first-use order. Tiles that share an allocation
/// share one entry, so a patterned picture fill is encoded once rather than once per tile.
fn shared_pictures(prims: &[Prim]) -> Vec<(&std::sync::Arc<Vec<u8>>, &str)> {
    let mut pictures: Vec<(&std::sync::Arc<Vec<u8>>, &str)> = Vec::new();
    for p in prims {
        if let Prim::Image { data, mime, alpha, .. } = p
            && !data.is_empty()
            && alpha.is_finite()
            && *alpha > 0.0
            && !pictures.iter().any(|(seen, seen_mime)| std::sync::Arc::ptr_eq(*seen, data) && *seen_mime == mime.as_str())
        {
            pictures.push((data, mime.as_str()));
        }
    }
    pictures
}

/// `<defs>` for the shared picture payloads, or `None` when their base64 text cannot fit.
fn picture_defs(pictures: &[(&std::sync::Arc<Vec<u8>>, &str)], ids: &[String], used: usize, budget: usize) -> Option<String> {
    let mut defs = String::from("<defs>");
    for (i, (data, mime)) in pictures.iter().enumerate() {
        let b64_len = data.len().div_ceil(3).saturating_mul(4);
        if used.saturating_add(defs.len()).saturating_add(b64_len).saturating_add(512) > budget {
            return None;
        }
        let _ = write!(
            defs,
            "<symbol id=\"{id}\" viewBox=\"0 0 1 1\" preserveAspectRatio=\"none\"><image width=\"1\" height=\"1\" preserveAspectRatio=\"none\" image-rendering=\"auto\" href=\"data:{};base64,{}\"/></symbol>",
            esc(mime),
            crate::io::base64_encode(data),
            id = ids[i]
        );
    }
    defs.push_str("</defs>");
    Some(defs)
}

/// `<defs>` for the text gradients, keyed by primitive index so the `<text>` reference resolves.
fn text_gradient_defs(text_gradients: &[(usize, gridcraft_chart::ChartGradient, [f32; 4])], ns: &str) -> String {
    let mut defs = String::from("<defs>");
    for (index, gradient, box_) in text_gradients {
        let [x0, y0, w, h] = *box_;
        let Some(local) = LinearTextGradient::new(gradient, w, h) else { continue };
        let start = local.start();
        let end = local.end();
        let _ = write!(
            defs,
            "<linearGradient id=\"chart-{ns}text-grad-{index}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">",
            num(x0 + start[0]),
            num(y0 + start[1]),
            num(x0 + end[0]),
            num(y0 + end[1])
        );
        for stop in local.stops() {
            let color = LinearTextGradient::stop_color(stop);
            let _ = write!(defs, "<stop offset=\"{:.4}\" stop-color=\"{}\"", stop.pos as f32 / 1000.0, hex(color));
            if color[3] != 255 {
                let _ = write!(defs, " stop-opacity=\"{:.2}\"", color[3] as f32 / 255.0);
            }
            defs.push_str("/>");
        }
        defs.push_str("</linearGradient>");
    }
    defs.push_str("</defs>");
    defs
}

/// The `<svg>` element, or `None` as soon as it grows past `budget` bytes.
fn prims_svg_within(prims: &[Prim], w: f32, h: f32, style: &str, budget: usize, ns: &str) -> Option<String> {
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"Helvetica,Arial,sans-serif\" style=\"{style}\">"
    );
    // A tiled picture fill repeats one payload across many primitives; encode each payload once
    // in `<defs>` so the base64 text does not multiply by the tile count and exhaust the page
    // budget. Tiles that share an allocation share the symbol.
    let pictures = shared_pictures(prims);
    let ids: Vec<String> = (0..pictures.len()).map(|i| format!("chart-{ns}pic-{i}")).collect();
    if !pictures.is_empty() {
        out.push_str(&picture_defs(&pictures, &ids, out.len(), budget)?);
    }
    // Text gradients use `userSpaceOnUse` over the run's own box, so the SVG gradient spans the
    // measured text and rotates with the `<text>` transform exactly like the screen fill.
    let text_gradients = text_gradients(prims);
    let mut text_gradients_emitted = false;
    if !text_gradients.is_empty() {
        let defs = text_gradient_defs(&text_gradients, ns);
        // Past the budget the run keeps its solid colour rather than referencing a missing def.
        if out.len().saturating_add(defs.len()) <= budget {
            out.push_str(&defs);
            text_gradients_emitted = true;
        }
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
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip } => {
                if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || *w <= 0.0 || *h <= 0.0 || data.is_empty() {
                    continue;
                }
                let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
                if alpha <= 0.0 {
                    continue;
                }
                let Some(id) =
                    pictures.iter().position(|(seen, seen_mime)| std::sync::Arc::ptr_eq(*seen, data) && *seen_mime == mime.as_str()).map(|i| &ids[i])
                else {
                    continue;
                };
                let crop = source.and_then(full_crop);
                // A degenerate polygon would clip everything away; drop it as the chart crate does.
                let clip: Option<&[[f32; 2]]> =
                    clip.as_deref().filter(|pts| pts.len() >= 3 && pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
                // The full picture is scaled so that its crop lands on the box, then clipped
                // to the box: the part outside the crop is never shown.
                let (ix, iy, iw, ih) = match crop {
                    Some([l, t, r, b]) => {
                        let (cw, ch) = (r - l, b - t);
                        (*x - l * *w / cw, *y - t * *h / ch, *w / cw, *h / ch)
                    }
                    None => (*x, *y, *w, *h),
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
                // A crop scales the picture beyond its box, so both clips are needed at once and
                // each sits on its own group: one clipPath unions its shapes, which would let the
                // box swallow the polygon. Both groups wrap the positioned `<use>` — an
                // absolute-coordinate clip on the `<use>` itself would be translated by its x/y.
                if let Some(id) = poly_id.as_ref() {
                    let _ = write!(out, "<g clip-path=\"url(#{id})\">");
                }
                if let Some(id) = crop_id.as_ref() {
                    let _ = write!(out, "<g clip-path=\"url(#{id})\">");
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
                if crop_id.is_some() {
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
                if text_gradients_emitted && text_gradient_index(&text_gradients, index) {
                    let _ = write!(out, " fill=\"url(#chart-{ns}text-grad-{index})\">{}</text>", esc(text));
                } else {
                    let _ = write!(out, " fill=\"{}\"{}>{}</text>", hex(*color), opacity("fill", *color), esc(text));
                }
            }
        }
    }
    out.push_str("</svg>");
    (out.len() <= budget).then_some(out)
}

/// The text primitives with a linear gradient, their measured box, and the run's gradient.
fn text_gradients(prims: &[Prim]) -> Vec<(usize, gridcraft_chart::ChartGradient, [f32; 4])> {
    let mut out = Vec::new();
    for (index, prim) in prims.iter().enumerate() {
        let Prim::Text { x, y, text, size, fill, format, align, valign, .. } = prim else { continue };
        let Some(gradient) = fill.gradient().filter(|gradient| LinearTextGradient::renderable(gradient)).cloned() else { continue };
        let bold = format.bold.unwrap_or(false);
        let italic = format.italic.unwrap_or(false);
        let name = format.name.as_deref().unwrap_or("");
        let font = if name.contains("Courier") {
            match (bold, italic) {
                (false, false) => gridcraft_pdf::Font::Courier,
                (true, false) => gridcraft_pdf::Font::CourierBold,
                (false, true) => gridcraft_pdf::Font::CourierOblique,
                (true, true) => gridcraft_pdf::Font::CourierBoldOblique,
            }
        } else if name.contains("Times") {
            match (bold, italic) {
                (false, false) => gridcraft_pdf::Font::TimesRoman,
                (true, false) => gridcraft_pdf::Font::TimesBold,
                (false, true) => gridcraft_pdf::Font::TimesItalic,
                (true, true) => gridcraft_pdf::Font::TimesBoldItalic,
            }
        } else {
            match (bold, italic) {
                (false, false) => gridcraft_pdf::Font::Helvetica,
                (true, false) => gridcraft_pdf::Font::HelveticaBold,
                (false, true) => gridcraft_pdf::Font::HelveticaOblique,
                (true, true) => gridcraft_pdf::Font::HelveticaBoldOblique,
            }
        };
        let width = gridcraft_pdf::text_width(font, *size, text);
        let box_ = gridcraft_chart::glyph_fill_box(*x, *y, width, *size, *align, *valign);
        // A run the gradient cannot cover keeps its solid colour, so the `<text>` never
        // references a `<linearGradient>` that `text_gradient_defs` would skip.
        if LinearTextGradient::new(&gradient, box_[2], box_[3]).is_some() {
            out.push((index, gradient, box_));
        }
    }
    out
}

fn text_gradient_index(gradients: &[(usize, gridcraft_chart::ChartGradient, [f32; 4])], index: usize) -> bool {
    gradients.iter().any(|(i, _, _)| *i == index)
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
    (r - l > 0.001 && b - t > 0.001 && [l, t, r, b] != [0.0, 0.0, 1.0, 1.0]).then_some([l, t, r, b])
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

    #[test]
    fn an_svg_past_its_byte_budget_is_left_out() {
        let rect = Prim::Rect { x: 1.0, y: 2.0, w: 3.0, h: 4.0, fill: Some([255, 0, 0, 255]), stroke: None, radius: 0.0 };
        let prims = vec![rect; 10_000];
        let full = prims_svg(&prims, 100.0, 50.0, "");
        assert!(full.len() > 100_000);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", full.len(), ""), Some(full.clone()));
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", full.len() - 1, ""), None);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", 1_000, ""), None);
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
                fill: Default::default(),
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
        let svg = prims_svg(std::slice::from_ref(&prim), 100.0, 100.0, "");
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"10\" y=\"20\" width=\"30\" height=\"40\""), "{svg}");
        // Two charts in one HTML document must not share definition ids.
        let ns = prims_svg_within(&[prim], 100.0, 100.0, "", usize::MAX, "7-").expect("svg");
        assert!(ns.contains("<use href=\"#chart-7-pic-0\""), "{ns}");
        assert!(ns.contains("<symbol id=\"chart-7-pic-0\""), "{ns}");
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
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("href=\"data:image/jpeg;base64,"), "{svg}");
        // The crop is half the picture's width: the whole picture is twice the box wide and
        // starts half a box to the left, so the crop lands exactly on the box.
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"-10\" y=\"20\" width=\"80\" height=\"40\""), "{svg}");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<rect x=\"10\" y=\"20\" width=\"40\" height=\"20\"/>"), "{svg}");
        assert!(svg.contains("clip-path=\"url(#img-clip-"), "{svg}");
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
            clip: Some(clip),
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<polygon points=\"10,20 50,20 10,60\" clip-rule=\"evenodd\"/>"), "{svg}");
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"10\" y=\"20\" width=\"40\" height=\"40\""), "{svg}");
        assert!(svg.contains("<g clip-path=\"url(#img-clip-"), "{svg}");
        // The clip sits on the group wrapping the positioned use, never on the use itself.
        let image = &svg[svg.find("<use ").unwrap()..];
        assert!(!image[..image.find("/>").unwrap()].contains("clip-path"), "the use must not carry the clip: {svg}");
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
            clip: Some(vec![[10.0, 20.0], [50.0, 20.0], [30.0, 40.0]]),
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert_eq!(svg.matches("<clipPath id=").count(), 2, "{svg}");
        assert!(svg.contains("<g clip-path=\"url(#img-clip-"), "the crop becomes a group clip: {svg}");
        assert!(svg.contains("</g>"), "{svg}");
        assert!(svg.contains("<use href=\"#chart-pic-0\" x=\"-10\" y=\"20\" width=\"80\" height=\"40\""), "{svg}");
        assert!(svg.contains("<polygon points=\"10,20 50,20 30,40\" clip-rule=\"evenodd\"/>"), "{svg}");
        // Both clips sit on groups wrapping the positioned use: neither is translated by x/y.
        let image = &svg[svg.find("<use ").unwrap()..];
        assert!(!image[..image.find("/>").unwrap()].contains("clip-path"), "the use must not carry a clip: {svg}");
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
        };
        assert_eq!(prims_svg_within(std::slice::from_ref(&prim), 10.0, 10.0, "", 1_000, ""), None);
        assert!(prims_svg(&[prim], 10.0, 10.0, "").contains("data:image/png;base64,"));
    }
    #[test]
    fn gradient_text_writes_a_linear_gradient_and_fills_with_it() {
        let mut gradient = gridcraft_chart::ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 128]);
        gradient.angle = Some(90.0);
        let text = Prim::Text {
            role: "title".into(),
            format: Default::default(),
            x: 100.0,
            y: 20.0,
            text: "Sales".into(),
            size: 20.0,
            color: [0, 0, 0, 255],
            fill: gridcraft_chart::TextFill::Gradient(Box::new(gradient)),
            bold: false,
            align: HAlign::Center,
            valign: VAlign::Top,
            rotation: 0.0,
        };
        let svg = prims_svg(&[text], 200.0, 60.0, "");
        assert!(svg.contains("<linearGradient id=\"chart-text-grad-0\" gradientUnits=\"userSpaceOnUse\""), "{svg}");
        assert!(svg.contains("stop-color=\"#ff0000\""), "{svg}");
        assert!(svg.contains("stop-color=\"#0000ff\""), "{svg}");
        assert!(svg.contains("stop-opacity=\"0.50\""), "the stop alpha survives: {svg}");
        assert!(svg.contains("fill=\"url(#chart-text-grad-0)\""), "{svg}");
        assert!(!svg.contains("fill=\"#000000\""), "the solid fill is replaced: {svg}");
        // A radial path keeps the solid fill and emits no definition.
        let mut radial = gridcraft_chart::ChartGradient::two_stop([255, 0, 0, 255], [0, 0, 255, 255]);
        radial.path = Some(gridcraft_model::ChartGradientPath::Circle);
        let radial = Prim::Text {
            role: "title".into(),
            format: Default::default(),
            x: 100.0,
            y: 20.0,
            text: "Sales".into(),
            size: 20.0,
            color: [7, 8, 9, 255],
            fill: gridcraft_chart::TextFill::Gradient(Box::new(radial)),
            bold: false,
            align: HAlign::Center,
            valign: VAlign::Top,
            rotation: 0.0,
        };
        let plain = prims_svg(&[radial], 200.0, 60.0, "");
        assert!(!plain.contains("<linearGradient"), "{plain}");
        assert!(plain.contains("fill=\"#070809\""), "{plain}");
    }
}
