//! Charts as inline SVG for Save as Web Page: the chart crate's drawing primitives, text included.

use std::fmt::Write as _;

use gridcraft_chart::{HAlign, Prim, Rgba, VAlign};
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
/// or an error for an element longer than `budget` bytes. `chart_index` namespaces the picture
/// symbols so several charts appended to one page keep distinct ids.
pub(crate) fn chart_svg(wb: &Workbook, sheet: usize, chart: &Chart, chart_index: usize, style: &str, budget: usize) -> crate::Result<Option<String>> {
    let (w, h) = (chart.anchor.width.min(MAX_SIDE), chart.anchor.height.min(MAX_SIDE));
    if !(w >= 1.0 && h >= 1.0) {
        return Ok(None);
    }
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let prims = gridcraft_chart::render(chart, &data, w, h, &HelveticaMeasure);
    match prims_svg_within(&prims, w, h, style, budget, chart_index) {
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

/// The `<svg>` element, or `None` as soon as it grows past `budget` bytes.
fn prims_svg_within(prims: &[Prim], w: f32, h: f32, style: &str, budget: usize, chart_index: usize) -> Option<String> {
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"Helvetica,Arial,sans-serif\" style=\"{style}\">"
    );
    // A tiled picture fill repeats one payload across many primitives; encode each payload once
    // in `<defs>` so the base64 text does not multiply by the tile count and exhaust the page
    // budget. Tiles that share an allocation share the symbol.
    let pictures = shared_pictures(prims);
    let ids: Vec<String> = (0..pictures.len()).map(|i| format!("chart-pic-{chart_index}-{i}")).collect();
    if !pictures.is_empty() {
        let mut defs = String::from("<defs>");
        for (i, (data, mime)) in pictures.iter().enumerate() {
            let b64_len = data.len().div_ceil(3).saturating_mul(4);
            if out.len().saturating_add(defs.len()).saturating_add(b64_len).saturating_add(512) > budget {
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
        out.push_str(&defs);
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
                let Some(id) =
                    pictures.iter().position(|(seen, seen_mime)| std::sync::Arc::ptr_eq(*seen, data) && *seen_mime == mime.as_str()).map(|i| &ids[i])
                else {
                    continue;
                };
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
            data: std::sync::Arc::new(b"png-bytes".to_vec()),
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
            data: std::sync::Arc::new(b"jpeg-bytes".to_vec()),
            mime: "image/jpeg".into(),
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
}
