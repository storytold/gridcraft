//! `cargo xtask widgets`: keeps the interface from drifting further from the suite's design system,
//! with the suite's own checker (craft-design-lint).
//!
//! The sources named in `design-lint.toml` are read for literal sizes, named colour constants,
//! style changes and stock tooltips. Each file's count per rule is held at the count in
//! `design-lint.baseline.toml`: a count may fall, never rise.
//!
//! `cargo xtask widgets`          fail if a count is above the baseline
//! `cargo xtask widgets --list`   print every finding
//! `cargo xtask widgets --write`  record the counts again, after removing findings
//!
//! The clippy half of the checker (the `clippy.toml` entries that refuse stock egui widgets and
//! raw colour constructors) is not adopted yet, so this does not check `clippy.toml`.

use std::path::Path;

use craft_design_lint::{Baseline, Config, check};

const CONFIG: &str = "design-lint.toml";
const BASELINE: &str = "design-lint.baseline.toml";

pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let config = Config::load(&root.join(CONFIG)).map_err(|e| e.to_string())?;
    let baseline = root.join(BASELINE);
    match args {
        [] => {
            let report = check(&config, root).map_err(|e| e.to_string())?;
            let result = Baseline::load(&baseline).map_err(|e| e.to_string())?.check(&report);
            print!("{}", result.render());
            if result.exit_code() == 0 {
                Ok(())
            } else {
                Err(format!(
                    "design-system findings above {BASELINE}: use a theme token or a shared control (`cargo xtask widgets --list` prints every finding)"
                ))
            }
        }
        ["--list"] => {
            print!("{}", check(&config, root).map_err(|e| e.to_string())?.render_with_table());
            Ok(())
        }
        ["--write"] => {
            let report = check(&config, root).map_err(|e| e.to_string())?;
            std::fs::write(&baseline, Baseline::from_report(&report).to_toml()).map_err(|e| format!("{}: {e}", baseline.display()))?;
            println!("wrote {BASELINE}: {}", report.summary_line());
            Ok(())
        }
        _ => Err("usage: cargo xtask widgets [--list|--write]".into()),
    }
}
