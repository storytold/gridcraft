//! Characters neither WinAnsiEncoding nor the CJK CID font can show, drawn in code as a Type3
//! font: one resource per standard face, so weight and slant follow the text around them.
//!
//! The Turkish lira sign (U+20BA) is the one such character: the standard fonts have no glyph for
//! it and Adobe-GB1 has none either, so a reader would show nothing or a substitute.
use std::fmt::Write as _;

use crate::{Error, Font, n};

/// Characters drawn here, in code order (code 1 is the first).
const CHARS: [char; 1] = ['\u{20BA}'];

/// The code of `c` in the drawn font, when it is drawn here.
pub(crate) fn code(c: char) -> Option<u8> {
    CHARS.iter().position(|&d| d == c).and_then(|i| u8::try_from(i + 1).ok())
}

/// A PDF hex string `< … >` of `text` in the drawn font's encoding.
pub(crate) fn pdf_string(text: &str) -> String {
    let mut s = String::with_capacity(text.len() * 2 + 2);
    s.push('<');
    for c in text.chars() {
        let _ = write!(s, "{:02X}", code(c).unwrap_or(1));
    }
    s.push('>');
    s
}

fn bold(face: Font) -> bool {
    matches!(face, Font::HelveticaBold | Font::HelveticaBoldOblique | Font::TimesBold | Font::TimesBoldItalic | Font::CourierBold | Font::CourierBoldOblique)
}

fn slanted(face: Font) -> bool {
    matches!(face, Font::HelveticaOblique | Font::HelveticaBoldOblique | Font::TimesItalic | Font::TimesBoldItalic | Font::CourierOblique | Font::CourierBoldOblique)
}

/// A filled outline of the lira sign for `face`, `width` units wide (1000 units to the em, y up),
/// and its bounds. Strokes are turned into polygons wound the same way, so a nonzero fill joins
/// them; a Type3 `d0` glyph then takes the text's fill colour.
fn lira(face: Font, width: f32) -> (String, [f32; 4]) {
    let t = if bold(face) { 130.0 } else { 84.0 };
    let shear = if slanted(face) { 0.212_556_56 } else { 0.0 };
    // Drawn in a 556-unit box (a Helvetica digit) and scaled to the face's digit width.
    let sx = width / 556.0;
    let half = t / 2.0;
    let mut stem = vec![[200.0, 718.0], [200.0, half]];
    // The foot sweeps right and curves up to the middle of the right side.
    let (p0, p1, p2, p3) = ([200.0, half], [400.0, half], [500.0 - half, 120.0], [500.0 - half, 340.0]);
    for i in 1..=12 {
        let u = i as f32 / 12.0;
        let v = 1.0 - u;
        let point = |k: usize| v * v * v * p0[k] + 3.0 * v * v * u * p1[k] + 3.0 * v * u * u * p2[k] + u * u * u * p3[k];
        stem.push([point(0), point(1)]);
    }
    let tick = t * 0.85;
    let strokes = [(stem, t), (vec![[70.0, 290.0], [400.0, 420.0]], tick), (vec![[70.0, 450.0], [400.0, 580.0]], tick)];
    let mut path = String::new();
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (line, w) in strokes {
        let outline = stroke_outline(&line, w);
        for (i, [x, y]) in outline.iter().enumerate() {
            let (x, y) = (x * sx + y * shear, *y);
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
            let _ = writeln!(path, "{} {} {}", n(x), n(y), if i == 0 { "m" } else { "l" });
        }
        path.push_str("h\n");
    }
    (path, bounds)
}

/// The polygon of a polyline stroked `w` wide with butt ends and mitred joins: the left side
/// forwards, then the right side backwards.
fn stroke_outline(line: &[[f32; 2]], w: f32) -> Vec<[f32; 2]> {
    let normal = |a: [f32; 2], b: [f32; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy).max(f32::EPSILON);
        [-dy / len, dx / len]
    };
    let normals: Vec<[f32; 2]> = line.windows(2).map(|p| normal(p[0], p[1])).collect();
    let offsets: Vec<[f32; 2]> = (0..line.len())
        .map(|i| {
            let before = normals.get(i.wrapping_sub(1)).or_else(|| normals.get(i)).copied().unwrap_or([0.0, 1.0]);
            let after = normals.get(i).copied().unwrap_or(before);
            let (mx, my) = (before[0] + after[0], before[1] + after[1]);
            let len = mx.hypot(my);
            // A miter is the bisector, lengthened by 1 / cos(half the turn); capped for sharp turns.
            let cos = (len / 2.0).max(0.25);
            if len <= f32::EPSILON { before } else { [mx / len / cos, my / len / cos] }
        })
        .collect();
    let half = w / 2.0;
    let left = line.iter().zip(&offsets).map(|(p, o)| [p[0] + o[0] * half, p[1] + o[1] * half]);
    let right = line.iter().zip(&offsets).rev().map(|(p, o)| [p[0] - o[0] * half, p[1] - o[1] * half]);
    left.chain(right).collect()
}

/// Writes the drawn font of `face` as object `id`, its ToUnicode CMap as `id + 1` and its glyph
/// procedure as `id + 2` ([`OBJECTS`] objects).
pub(crate) fn write_font(out: &mut craft_pdf::classic::Writer, id: u32, face: Font) -> Result<(), Error> {
    let width = f32::from(face.char_width('\u{20BA}'));
    let (path, [x0, y0, x1, y1]) = lira(face, width);
    let (cmap_id, proc_id) = (id + 1, id + 2);
    let cmap = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /GridCraftDrawnUnicode def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n1 beginbfchar\n<01> <20BA>\nendbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
    out.object(
        id,
        &format!(
            "<< /Type /Font /Subtype /Type3 /Name /GridCraftDrawn /FontBBox [{} {} {} {}] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /lira {proc_id} 0 R >> /Encoding << /Type /Encoding /Differences [1 /lira] >> /FirstChar 1 /LastChar 1 /Widths [{}] /Resources << >> /ToUnicode {cmap_id} 0 R >>",
            n(x0.floor()),
            n(y0.floor()),
            n(x1.ceil()),
            n(y1.ceil()),
            n(width)
        ),
    )?;
    out.stream(cmap_id, "", cmap.as_bytes())?;
    out.stream(proc_id, "", format!("{} 0 d0\n{path}f\n", n(width)).as_bytes())?;
    Ok(())
}

/// Objects one drawn font takes.
pub(crate) const OBJECTS: u32 = 3;

#[cfg(test)]
pub(crate) fn outline(face: Font) -> (String, [f32; 4]) {
    lira(face, f32::from(face.char_width('\u{20BA}')))
}
