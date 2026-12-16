//! Optional comparison with the gcf002c-proof regressions.
//!
//! The prototype's fixtures and PNG baselines are large and stay outside this
//! repository. Set `GCF002C_PROOF` to the proof directory to run it; otherwise
//! the test reports why it skipped. `GCF001C_DATA` overrides the media folder
//! (default: `<proof>/../gcf001c/data`).

use std::path::{Path, PathBuf};

use gridcraft_vector::{RasterSize, RenderLimits, parse, rasterize};

const CASES: &[(&str, &str, &str)] = &[
    ("raster_small", "gcf001c/data/raster_small.emf", "gcf002c-proof/output/raster_small.png"),
    ("raster_large", "gcf001c/data/raster_large.emf", "gcf002c-proof/output/raster_large.png"),
    ("vector", "gcf001c/data/vector.emf", "gcf002c-proof/output/vector_640x361.png"),
    ("vector_wmf", "gcf001c/data/vector.wmf", "gcf002c-proof/output/vector_wmf_640x360.png"),
    ("mixed", "gcf001c/data/mixed.emf", "gcf002c-proof/r2/mixed_640x360.png"),
    ("vector_simple", "gcf002c-proof/fixtures/vector_simple.emf", "gcf002c-proof/output/vector_simple.png"),
    ("dash_solid", "gcf002c-proof/fixtures/dash_solid.emf", "gcf002c-proof/output/dash_solid_100.png"),
    ("styles", "gcf002c-proof/fixtures/styles.emf", "gcf002c-proof/output/styles_100.png"),
    ("transforms", "gcf002c-proof/r3/transforms.emf", "gcf002c-proof/r3/transforms_640x360.png"),
    ("clips", "gcf002c-proof/r4/clips.emf", "gcf002c-proof/r4/clips_640x360.png"),
    ("pattern", "gcf002c-proof/r5/pattern.emf", "gcf002c-proof/r5/pattern_640x360.png"),
    ("alpha", "gcf002c-proof/r6/alpha.emf", "gcf002c-proof/r6/alpha_640x360.png"),
];

fn media_root(proof: &Path) -> PathBuf {
    std::env::var_os("GCF001C_DATA").map_or_else(|| proof.parent().expect("proof has a parent").join("gcf001c/data"), PathBuf::from)
}

fn path_for(base: &Path, media: &Path, relative: &str) -> PathBuf {
    if let Some(rest) = relative.strip_prefix("gcf001c/data/") {
        media.join(rest)
    } else if let Some(rest) = relative.strip_prefix("gcf002c-proof/") {
        base.join(rest)
    } else {
        base.join(relative)
    }
}

#[test]
fn prototype_regressions_match_decoded_rgba() {
    let Some(proof_os) = std::env::var_os("GCF002C_PROOF") else {
        eprintln!("skip prototype comparison: GCF002C_PROOF is not set");
        return;
    };
    let proof = PathBuf::from(proof_os);
    let media = media_root(&proof);
    let limits = RenderLimits::default();
    let mut failures = 0usize;
    println!("{:<15} {:>11} {:>6} {:>10} {:>9}  reason", "case", "size", "exact", "diff px", "max diff");
    for (name, fixture, baseline) in CASES {
        let fixture = path_for(&proof, &media, fixture);
        let baseline = path_for(&proof, &media, baseline);
        let expected = image::load_from_memory(&std::fs::read(&baseline).expect("baseline reads")).expect("baseline decodes").to_rgba8();
        let expected_size = RasterSize::new(expected.width(), expected.height()).expect("baseline size");
        let parsed = parse(&std::fs::read(&fixture).expect("fixture reads"), &limits).expect("fixture parses");
        let got = rasterize(&parsed, expected_size, &limits).expect("fixture renders");
        assert_eq!(got.size(), expected_size, "{name}");
        let expected = expected.as_raw();
        let mut diff_pixels = 0usize;
        let mut max_diff = 0u8;
        for (want, have) in expected.chunks_exact(4).zip(got.rgba().chunks_exact(4)) {
            let pixel_diff = want.iter().zip(have).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            if pixel_diff != 0 {
                diff_pixels += 1;
                max_diff = max_diff.max(pixel_diff);
            }
        }
        let exact = diff_pixels == 0;
        if !exact {
            failures += 1;
        }
        println!(
            "{name:<15} {:>5}x{:<5} {:>6} {diff_pixels:>10} {max_diff:>9}  {}",
            expected_size.width(),
            expected_size.height(),
            exact,
            if exact { "none" } else { "pixel difference" }
        );
    }
    assert_eq!(failures, 0, "{failures} prototype regression(s) differ");
}
