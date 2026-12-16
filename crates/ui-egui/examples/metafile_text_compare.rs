//! GC-EMF-004D §7: render the text fixtures through the production CatalogResolver
//! (not a single-face test resolver) and print which faces it actually chose.
//!
//! cargo run --release -p gridcraft-ui-egui --example metafile_text_compare -- <out-dir>
//!
//! Saves one PNG per fixture (640x512, composited on white) into <out-dir> and prints
//! the resolver's face choices with collection indices and weights.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gridcraft_ui_egui::metafile_fonts::CatalogResolver;
use gridcraft_vector::{FontRequest, FontResolver, RasterSize, RenderLimits, ResolvedFace, TextLimits};

struct Logging {
    inner: CatalogResolver,
    log: Arc<Mutex<Vec<String>>>,
}

impl FontResolver for Logging {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace> {
        let face = self.inner.resolve(request);
        let line = match &face {
            Some(f) => format!(
                "resolve family={:?} weight={} italic={} charset={} -> FaceId({}) index={} upem={} ascent={} descent={} weight={} italic={} bytes={}",
                request.family,
                request.weight,
                request.italic,
                request.charset,
                f.id.0,
                f.index,
                f.upem,
                f.ascent,
                f.descent,
                f.weight,
                f.italic,
                f.data.len()
            ),
            None => format!("resolve family={:?} -> None", request.family),
        };
        self.log.lock().unwrap().push(line);
        face
    }
    fn fallback_for(&self, ch: char, exclude: &[gridcraft_vector::FaceId]) -> Option<ResolvedFace> {
        let face = self.inner.fallback_for(ch, exclude);
        let line = match &face {
            Some(f) => format!("fallback ch={ch:?} exclude={exclude:?} -> FaceId({}) index={} bytes={}", f.id.0, f.index, f.data.len()),
            None => format!("fallback ch={ch:?} exclude={exclude:?} -> None"),
        };
        self.log.lock().unwrap().push(line);
        face
    }
    fn generation(&self) -> u64 {
        self.inner.generation()
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../vector/tests/fixtures").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

const FILES: &[&str] = &[
    "text_latin.emf",
    "text_cyrillic.emf",
    "text_engineering.emf",
    "text_styles.emf",
    "text_align.emf",
    "text_rotated.emf",
    "text_background.emf",
    "text_advances.emf",
    "text_clipped.emf",
    "text_poly.emf",
    "text_decor.emf",
    "text_mixed.emf",
    "text_missing_glyph.emf",
    "text_missing_font.emf",
    "text_combining.emf",
    "text_cyrillic.wmf",
    "text_width.emf",
];

/// This example is native-only; the clock read follows clippy.toml's guidance.
#[allow(clippy::disallowed_methods)]
fn mono_start() -> std::time::Instant {
    std::time::Instant::now()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args().nth(1).ok_or("usage: metafile_text_compare <out-dir>")?;
    std::fs::create_dir_all(&out_dir)?;
    let t0 = mono_start();
    let log = Arc::new(Mutex::new(Vec::new()));
    let resolver = Logging { inner: CatalogResolver::new(), log: Arc::clone(&log) };
    println!("catalog resolver created in {:.1} ms, generation={}", t0.elapsed().as_secs_f64() * 1e3, resolver.generation());
    // Wait for the background scan so every fixture renders through native faces
    // (resolves fall back to bundled faces, without blocking, until it lands).
    let t1 = mono_start();
    while !resolver.inner.catalog_ready() && t1.elapsed() < std::time::Duration::from_secs(60) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    println!(
        "catalog ready={} after {:.1} ms, generation={}",
        resolver.inner.catalog_ready(),
        t1.elapsed().as_secs_f64() * 1e3,
        resolver.generation()
    );
    let arial = resolver.inner.resolve(&FontRequest { family: "Arial", weight: 400, italic: false, charset: 1 });
    println!("Arial resolves to {:?}", arial.map(|f| (f.id.0, f.index, f.data.len())));

    let limits = RenderLimits::default();
    for file in FILES {
        let bytes = fixture(file);
        let parsed = gridcraft_vector::parse(&bytes, &limits)?;
        let raster = gridcraft_vector::rasterize_with_fonts(&parsed, RasterSize::new(640, 512)?, &limits, &resolver, &TextLimits::default())?;
        let (w, h) = (640u32, 512u32);
        let mut img = image::RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let (r, g, b, a) = (raster.rgba()[i] as u32, raster.rgba()[i + 1] as u32, raster.rgba()[i + 2] as u32, raster.rgba()[i + 3] as u32);
                let blend = |c: u32| ((c * a + 255 * (255 - a)) / 255) as u8;
                img.put_pixel(x, y, image::Rgb([blend(r), blend(g), blend(b)]));
            }
        }
        let stem = if file.ends_with(".wmf") { format!("{}-wmf", file.trim_end_matches(".wmf")) } else { file.trim_end_matches(".emf").to_string() };
        let out_path = PathBuf::from(&out_dir).join(format!("{stem}.png"));
        img.save(&out_path)?;
        println!("rendered {file} -> {}", out_path.display());
        // Per-fixture face choices (deduped), attributed to this fixture.
        let mut seen = std::collections::HashSet::new();
        let mut lines = log.lock().unwrap();
        for line in lines.iter() {
            if seen.insert(line.clone()) {
                println!("face[{stem}] {line}");
            }
        }
        lines.clear();
    }
    Ok(())
}
