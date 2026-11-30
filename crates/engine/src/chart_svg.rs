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
/// or an error for an element longer than `budget` bytes.
pub(crate) fn chart_svg(wb: &Workbook, sheet: usize, chart: &Chart, style: &str, budget: usize) -> crate::Result<Option<String>> {
    let (w, h) = (chart.anchor.width.min(MAX_SIDE), chart.anchor.height.min(MAX_SIDE));
    if !(w >= 1.0 && h >= 1.0) {
        return Ok(None);
    }
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let prims = gridcraft_chart::render(chart, &data, w, h, &HelveticaMeasure);
    match prims_svg_within(&prims, w, h, style, budget) {
        Some(svg) => Ok(Some(svg)),
        None => Err(crate::EngineError::Other(format!(
            "the charts would make the web page over {} MiB. Save as .xlsx or PDF instead.",
            MAX_PAGE_SVG_BYTES / (1024 * 1024)
        ))),
    }
}

#[cfg(test)]
fn prims_svg(prims: &[Prim], w: f32, h: f32, style: &str) -> String {
    prims_svg_within(prims, w, h, style, usize::MAX).unwrap_or_default()
}

/// The `<svg>` element, or `None` as soon as it grows past `budget` bytes.
fn prims_svg_within(prims: &[Prim], w: f32, h: f32, style: &str, budget: usize) -> Option<String> {
    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"Helvetica,Arial,sans-serif\" style=\"{style}\">"
    );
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
            Prim::Image { x, y, w, h, data, mime, alpha, source } => {
                if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || *w <= 0.0 || *h <= 0.0 || data.is_empty() {
                    continue;
                }
                let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
                if alpha <= 0.0 {
                    continue;
                }
                // The data URI is a third longer than the picture: refuse it before building
                // the string, so an oversized fill cannot allocate past the element's budget.
                let b64_len = data.len().div_ceil(3).saturating_mul(4);
                if out.len().saturating_add(b64_len).saturating_add(512) > budget {
                    return None;
                }
                let crop = source.and_then(full_crop);
                if let Some(c) = crop {
                    let (l, t, r, b) = (c[0], c[1], c[2], c[3]);
                    let (cw, ch) = (r - l, b - t);
                    // The full picture is scaled so that its crop lands on the box, then clipped
                    // to the box: the part outside the crop is never shown.
                    let (iw, ih, ix, iy) = (w / cw, h / ch, x - l * w / cw, y - t * h / ch);
                    let _ = write!(
                        out,
                        "<defs><clipPath id=\"{}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath></defs>\
                         <image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" image-rendering=\"auto\" clip-path=\"url(#{})\"",
                        image_clip_id(*x, *y, *w, *h, c),
                        num(*x),
                        num(*y),
                        num(*w),
                        num(*h),
                        num(ix),
                        num(iy),
                        num(iw),
                        num(ih),
                        image_clip_id(*x, *y, *w, *h, c),
                    );
                } else {
                    let _ = write!(
                        out,
                        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" image-rendering=\"auto\"",
                        num(*x),
                        num(*y),
                        num(*w),
                        num(*h)
                    );
                }
                let _ = write!(out, " href=\"data:{};base64,{}\" opacity=\"{:.2}\"/>", esc(mime), crate::io::base64_encode(data), alpha);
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
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", full.len()), Some(full.clone()));
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", full.len() - 1), None);
        assert_eq!(prims_svg_within(&prims, 100.0, 50.0, "", 1_000), None);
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
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("<image x=\"10\" y=\"20\" width=\"30\" height=\"40\""), "{svg}");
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
        };
        let svg = prims_svg(&[prim], 100.0, 100.0, "");
        assert!(svg.contains("href=\"data:image/jpeg;base64,"), "{svg}");
        // The crop is half the picture's width: the whole picture is twice the box wide and
        // starts half a box to the left, so the crop lands exactly on the box.
        assert!(svg.contains("<image x=\"-10\" y=\"20\" width=\"80\" height=\"40\"") , "{svg}");
        assert!(svg.contains("<clipPath id=\"img-clip-"), "{svg}");
        assert!(svg.contains("<rect x=\"10\" y=\"20\" width=\"40\" height=\"20\"/>"), "{svg}");
        assert!(svg.contains("clip-path=\"url(#img-clip-"), "{svg}");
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
        };
        assert_eq!(prims_svg_within(std::slice::from_ref(&prim), 10.0, 10.0, "", 1_000), None);
        assert!(prims_svg(&[prim], 10.0, 10.0, "").contains("data:image/png;base64,"));
    }
}
