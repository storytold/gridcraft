//! Copy as Picture: the engine's SVG of the selection drawn to pixels.

use std::sync::{Arc, OnceLock};

use craft_svg::tree::{self, usvg};

/// Pixels per SVG unit: twice the sheet's size, so the picture stays sharp on high-DPI screens
/// and in chat apps that scale it.
const SCALE: f32 = 2.0;
/// Most bytes of pixels a picture may take while it is drawn.
const PIXEL_BUDGET: u64 = 256 * 1024 * 1024;

/// The fonts pictures draw with: the system's where there are any, and GridCraft's bundled sans
/// face, which stands in for the sheet's fonts when the system lacks them (always on the web).
fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            #[cfg(not(target_arch = "wasm32"))]
            db.load_system_fonts();
            db.load_font_data(epaint_default_fonts::UBUNTU_LIGHT.to_vec());
            let has = |family: &str| db.faces().any(|f| f.families.iter().any(|(name, _)| name.eq_ignore_ascii_case(family)));
            if !has("Arial") {
                let fallback = ["Liberation Sans", "DejaVu Sans", "Helvetica", "Ubuntu"].into_iter().find(|f| has(f)).unwrap_or("Ubuntu");
                db.set_sans_serif_family(fallback);
            }
            Arc::new(db)
        })
        .clone()
}

/// The picture `svg` draws, at [`SCALE`] pixels per unit.
pub(super) fn svg_to_image(svg: &str) -> Result<image::RgbaImage, String> {
    let options = usvg::Options { fontdb: fonts(), ..usvg::Options::default() };
    let tree = tree::parse_text(svg, &tree::Limits::default(), &options).map_err(|e| format!("The picture couldn't be drawn: {e}"))?;
    let size = tree.size();
    let (w, h) = ((size.width() * SCALE).ceil() as u32, (size.height() * SCALE).ceil() as u32);
    let ts = tree::draw::tiny_skia::Transform::from_scale(SCALE, SCALE);
    let pixmap = tree::draw::render(&tree, ts, w, h, 0, PIXEL_BUDGET).map_err(|e| format!("The selection is too large to copy as a picture: {}", e.message))?;
    // tiny-skia keeps premultiplied alpha; the background is opaque, so the bytes are plain RGBA.
    image::RgbaImage::from_raw(w, h, pixmap.take()).ok_or_else(|| "The picture couldn't be drawn.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_in_a_cell_draws_dark_pixels() {
        let blank = svg_to_image(r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="20"><rect width="80" height="20" fill="#fff"/></svg>"##).unwrap();
        let text = svg_to_image(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="20" font-family="Calibri,Carlito,Arial,sans-serif"><rect width="80" height="20" fill="#fff"/><text x="3" y="15" font-size="14">Ninama</text></svg>"##,
        )
        .unwrap();
        let dark = |img: &image::RgbaImage| img.pixels().filter(|p| p.0[0] < 128).count();
        assert_eq!(dark(&blank), 0);
        assert!(dark(&text) > 0, "the cell text was not drawn");
    }
}
