//! `cargo xtask web-fonts`: the Trunk `post_build` hook (`apps/gridcraft-web/Trunk.toml`).
//! Publishes the craft-fonts Indic faces that the web build fetches on demand (`WEB_SERVED` in
//! `crates/ui-egui/src/craft_fonts_policy.rs`) into `<TRUNK_STAGING_DIR>/fonts/ui/`, using the
//! same `craft_fonts_build::Embed::serve` that `crates/ui-egui/build.rs` uses to emit
//! `SERVED_FONTS`.
//!
//! A no-op when `CRAFT_FONTS_DIR` is unset.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "../../crates/ui-egui/src/craft_fonts_policy.rs"]
mod policy;

/// Where the site serves the interface font stack's on-demand faces: the URL prefix
/// `crates/ui-egui/build.rs` gives them in `SERVED_FONTS`.
const SERVED_URL: &str = "fonts/ui/";

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

/// Private temporary directory removed on drop (avoids adding a `tempfile` dependency to xtask).
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> Result<Self, String> {
        let base = std::env::temp_dir();
        for _ in 0..32 {
            let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("gridcraft-web-fonts-{}-{seq}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("scratch folder {}: {e}", path.display())),
            }
        }
        Err("could not create a unique scratch folder".into())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The hook: reads `CRAFT_FONTS_DIR` and Trunk's `TRUNK_STAGING_DIR`.
pub fn run(root: &Path) -> Result<(), String> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    run_with(root, var("CRAFT_FONTS_DIR"), var("TRUNK_STAGING_DIR"))
}

fn run_with(root: &Path, craft_fonts: Option<PathBuf>, staging: Option<PathBuf>) -> Result<(), String> {
    let Some(dir) = craft_fonts else { return Ok(()) };
    let dir = if dir.is_absolute() { dir } else { root.join(dir) };
    let staging = staging.ok_or("TRUNK_STAGING_DIR is unset: run this as the Trunk post_build hook")?;
    let published = serve(&dir, &staging, None)?;
    println!("web-fonts: published {published} interface font(s) into {}", staging.join(SERVED_URL).display());
    Ok(())
}

/// Publish the `WEB_SERVED` faces from `dir` into `site/fonts/ui/` using `Embed::serve`.
fn serve(dir: &Path, site: &Path, required: Option<bool>) -> Result<usize, String> {
    let scratch = ScratchDir::new()?;
    let embed = craft_fonts_build::Embed::new().dir(dir);
    let embed = match required {
        Some(required) => embed.required(required),
        None => embed.required(false),
    };
    let served = embed
        .filter(|f| policy::web_served(&f.family, &f.style))
        .serve(site.join(SERVED_URL), SERVED_URL)
        .write(scratch.path().join("served.rs"));
    served.map(|faces| faces.len()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_craft_fonts_the_hook_does_nothing() {
        run_with(Path::new("/nonexistent"), None, None).unwrap();
    }

    #[test]
    fn publishes_only_web_served_faces_into_fonts_ui() {
        let scratch = ScratchDir::new().unwrap();
        let dir = scratch.path().join("craft-fonts");
        let site = scratch.path().join("site");
        std::fs::create_dir_all(dir.join("fonts/devanagari")).unwrap();
        std::fs::create_dir_all(dir.join("fonts/other")).unwrap();
        let bytes = b"font bytes";
        let sha = craft_fonts_build_sha256(bytes);
        std::fs::write(dir.join("fonts/devanagari/NotoSansDevanagari-Regular.ttf"), bytes).unwrap();
        std::fs::write(dir.join("fonts/devanagari/OFL.txt"), b"licence").unwrap();
        std::fs::write(dir.join("fonts/other/Other-Regular.ttf"), bytes).unwrap();
        std::fs::write(dir.join("fonts/other/OFL.txt"), b"licence").unwrap();
        std::fs::write(
            dir.join("fonts/manifest.txt"),
            format!(
                "# family | style | file | scripts | licence | licence file | sha256 | source\n\
                 Noto Sans Devanagari | Regular | fonts/devanagari/NotoSansDevanagari-Regular.ttf | Deva | OFL-1.1 | fonts/devanagari/OFL.txt | {sha} | https://example.invalid\n\
                 Other Sans | Regular | fonts/other/Other-Regular.ttf | Latn | OFL-1.1 | fonts/other/OFL.txt | {sha} | https://example.invalid\n"
            ),
        )
        .unwrap();
        let count = serve(&dir, &site, Some(false)).unwrap();
        assert_eq!(count, 1);
        assert!(site.join("fonts/ui/devanagari/NotoSansDevanagari-Regular.ttf").exists());
        assert!(site.join("fonts/ui/devanagari/OFL.txt").exists());
        assert!(!site.join("fonts/ui/other/Other-Regular.ttf").exists());
    }

    fn craft_fonts_build_sha256(bytes: &[u8]) -> String {
        // Compute SHA-256 of `b"font bytes"` as a fixed test constant when matching the fixture.
        assert_eq!(bytes, b"font bytes");
        "ee2e88308610019dce3856035fb572b7675dc9d4c990091374349476b5beecb1".into()
    }
}
