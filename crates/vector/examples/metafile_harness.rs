//! GC-EMF-008-R1 (GC-F012): reproducible mutation/probe harness built from
//! the current sources (this crate's example), replacing the old external
//! compare-tool binary whose provenance could not be tied to the code under
//! test.
//!
//! `metafile_harness probe <file>` runs detect, parse, ensure_complete,
//! rasterize at a bounded 160x120 target and rasterize_with_fonts (bundled
//! test face) as separate stages, each under catch_unwind. Legitimate `Err`
//! results are reported per stage and exit 0; any panic is reported per
//! stage and exits 3. The caller applies its own watchdog timeout.
//!
//! `metafile_harness render <file> <fontfile|-> <out.png> <w> <h>` renders
//! the full pipeline composited on white (the old compare-tool `renderfull`
//! semantics) for the GDI/GDI+ comparisons. Errors exit 1.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use gridcraft_vector::{
    FaceId, FontRequest, FontResolver, MetafileError, RasterSize, RenderLimits, ResolvedFace, TextLimits, detect_format, parse, rasterize,
    rasterize_with_fonts,
};

struct OneFace(ResolvedFace);

impl FontResolver for OneFace {
    fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
        Some(self.0.clone())
    }
}

fn bundled_face() -> Result<ResolvedFace, MetafileError> {
    ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false)
        .map_err(|_| MetafileError::Malformed("bundled test face invalid".into()))
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // CR-020: emit non-ASCII as UTF-8 directly. Formatting a
            // supplementary character as \uXXXXX (minimum-width 4) yields
            // five hex digits, which JSON decoders read as \uXXXX + literal.
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn stage<F>(f: F) -> (String, bool)
where
    F: FnOnce() -> Result<String, String>,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(s)) => (s, false),
        Ok(Err(e)) => (format!("err:{e}"), false),
        Err(_) => ("PANIC".to_string(), true),
    }
}

fn probe(bytes: &[u8]) -> i32 {
    let limits = RenderLimits::DEFAULT;
    let size = || RasterSize::new(160, 120).err().map(|e| e.to_string());
    let (detect, p1) = stage(|| detect_format(bytes).map(|f| format!("{f:?}")).map_err(|e| e.to_string()));
    let (parse_s, p2) = stage(|| {
        let parsed = parse(bytes, &limits).map_err(|e| e.to_string())?;
        let d = parsed.diagnostics();
        Ok(format!(
            "items={} text={} skipped={} truncated={} dropped={} ignored_clips={} unplayed={} plus={} stubs={} sound={} other={}",
            parsed.item_count(),
            parsed.has_text(),
            d.skipped_records,
            d.truncated,
            d.dropped_images,
            d.ignored_clips,
            d.unplayed_raster_ops,
            parsed.has_emfplus(),
            parsed.emfplus_stub_bitblts(),
            parsed.emfplus_scan_sound(),
            parsed.emfplus_other_unplayed()
        ))
    });
    let (ensure, p3) = stage(|| {
        let parsed = parse(bytes, &limits).map_err(|e| e.to_string())?;
        parsed.ensure_complete().map(|()| "ok".to_string()).map_err(|e| e.to_string())
    });
    let (raster, p4) = stage(|| {
        if let Some(e) = size() {
            return Err(e);
        }
        let parsed = parse(bytes, &limits).map_err(|e| e.to_string())?;
        rasterize(&parsed, RasterSize::new(160, 120).map_err(|e| e.to_string())?, &limits)
            .map(|r| format!("ok:{}x{}", r.size().width(), r.size().height()))
            .map_err(|e| e.to_string())
    });
    let (fonts, p5) = stage(|| {
        let face = bundled_face().map_err(|e| e.to_string())?;
        let parsed = parse(bytes, &limits).map_err(|e| e.to_string())?;
        rasterize_with_fonts(&parsed, RasterSize::new(160, 120).map_err(|e| e.to_string())?, &limits, &OneFace(face), &TextLimits::default())
            .map(|r| format!("ok:{}x{}", r.size().width(), r.size().height()))
            .map_err(|e| e.to_string())
    });
    let (texts, p6) = stage(|| {
        let picture = craft_metafile::parse(bytes).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in &picture.items {
            if let craft_metafile::Item::Text(t) = item {
                out.push(format!("\"{}\"", esc(&t.text)));
            }
        }
        Ok(format!("[{}]", out.join(",")))
    });
    let panicked = p1 || p2 || p3 || p4 || p5 || p6;
    let texts_json = if texts.starts_with('[') { texts.clone() } else { format!("\"{}\"", esc(&texts)) };
    println!(
        "{{\"detect\":\"{}\",\"parse\":\"{}\",\"ensure\":\"{}\",\"rasterize\":\"{}\",\"fonts\":\"{}\",\"texts\":{}}}",
        esc(&detect),
        esc(&parse_s),
        esc(&ensure),
        esc(&raster),
        esc(&fonts),
        texts_json
    );
    if panicked { 3 } else { 0 }
}

fn render(args: &[String]) -> i32 {
    // render <file> <fontfile|-> <out.png> <w> <h>
    let bytes = match std::fs::read(&args[2]) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("read {}: {e}", args[2]);
            return 1;
        }
    };
    let limits = RenderLimits::DEFAULT;
    let parsed = match parse(&bytes, &limits) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("parse: {e}");
            return 1;
        }
    };
    let (w, h): (u32, u32) = match (args[5].parse(), args[6].parse()) {
        (Ok(w), Ok(h)) => (w, h),
        _ => {
            eprintln!("bad size");
            return 1;
        }
    };
    let size = match RasterSize::new(w, h) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("size: {e}");
            return 1;
        }
    };
    let raster = if args[3] == "-" {
        rasterize(&parsed, size, &limits)
    } else {
        let font_bytes: Arc<[u8]> = match std::fs::read(&args[3]) {
            Ok(b) => b.into(),
            Err(e) => {
                eprintln!("read font {}: {e}", args[3]);
                return 1;
            }
        };
        match ResolvedFace::from_bytes(FaceId(1), font_bytes, 0, Arc::default(), 400.0, false) {
            Ok(face) => rasterize_with_fonts(&parsed, size, &limits, &OneFace(face), &TextLimits::default()),
            Err(e) => {
                eprintln!("font: {e}");
                return 1;
            }
        }
    };
    let raster = match raster {
        Ok(r) => r,
        Err(e) => {
            eprintln!("rasterize: {e}");
            return 1;
        }
    };
    let mut img = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let (r, g, b, a) =
                (u32::from(raster.rgba()[i]), u32::from(raster.rgba()[i + 1]), u32::from(raster.rgba()[i + 2]), u32::from(raster.rgba()[i + 3]));
            let blend = |c: u32| ((c * a + 255 * (255 - a)) / 255) as u8;
            img.put_pixel(x, y, image::Rgb([blend(r), blend(g), blend(b)]));
        }
    }
    match img.save(&args[4]) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("save {}: {e}", args[4]);
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    std::panic::set_hook(Box::new(|_| {}));
    std::process::exit(match args.get(1).map(String::as_str) {
        Some("probe") if args.len() == 3 => match std::fs::read(&args[2]) {
            Ok(bytes) => probe(&bytes),
            Err(e) => {
                eprintln!("read {}: {e}", args[2]);
                2
            }
        },
        Some("render") if args.len() == 7 => render(&args),
        _ => {
            eprintln!("usage: metafile_harness probe <file> | render <file> <fontfile|-> <out.png> <w> <h>");
            2
        }
    });
}
