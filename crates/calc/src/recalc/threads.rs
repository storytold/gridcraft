use gridcraft_core::count::{WrittenCount, cut_for_warning, read_count};

/// Levels with fewer formulas than this are calculated on the main thread: starting threads
/// would cost more than they save. `GRIDCRAFT_PARALLEL_MIN` overrides it (tests thread tiny
/// levels to shake the worker path).
const PARALLEL_MIN: usize = 512;

/// Most calculation threads used, whatever the processors present: Excel's specifications and
/// limits list "Processor Cores: 64"
/// (<https://support.microsoft.com/en-us/office/excel-specifications-and-limits-1672b34d-7043-467e-8e27-269d656771c3>).
/// A ceiling, not a target: scaling past 64 threads has not been measured.
pub(crate) const MAX_AUTO_THREADS: usize = 64;

/// The processors [`thread_count`] counts out of `present`: at least one, at most
/// [`MAX_AUTO_THREADS`].
pub(crate) fn processors_used(present: usize) -> usize {
    present.clamp(1, MAX_AUTO_THREADS)
}

/// Calculation threads for `calc`: one on wasm, when multi-threaded calculation is off, or when
/// the machine has one processor; else the manual count or, for 0, the automatic count (the
/// processors present), at most the processors present and [`MAX_AUTO_THREADS`].
/// `GRIDCRAFT_CALC_THREADS` in the environment is a testing override (to time or rule out
/// threading without editing the file): it replaces the workbook's settings, multi-threaded
/// calculation off included, still within the processors present and [`MAX_AUTO_THREADS`] and one
/// on wasm; 0 means the automatic count there too.
pub fn thread_count(calc: &gridcraft_model::CalcSettings) -> usize {
    static OVERRIDE: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    if cfg!(target_arch = "wasm32") {
        return 1;
    }
    // A count never exceeds the processors present: the workbook's setting travels with the
    // file, and 64 workers on a 2-core machine would only cost memory.
    // Read once: on Linux each call opens the cgroup files.
    static CORES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let cores = *CORES.get_or_init(|| processors_used(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)));
    count_with_override(*OVERRIDE.get_or_init(|| env_number("GRIDCRAFT_CALC_THREADS")), calc, cores)
}

/// The count [`thread_count`] gives on a native build with `cores` processors to use
/// ([`processors_used`]): `over`, the `GRIDCRAFT_CALC_THREADS` override, replaces the settings,
/// multi-threaded calculation off included, with 0 for the automatic count; without it, one when
/// multi-threaded calculation is off, else the manual count or, for 0, the automatic count. The
/// automatic count is `cores`, and no count is more.
pub(crate) fn count_with_override(over: Option<usize>, calc: &gridcraft_model::CalcSettings, cores: usize) -> usize {
    if let Some(n) = over {
        return if n == 0 { cores } else { n.min(cores) };
    }
    if !calc.multi_threaded {
        return 1;
    }
    if calc.threads > 0 { (calc.threads as usize).min(cores) } else { cores }
}

/// [`PARALLEL_MIN`], or `GRIDCRAFT_PARALLEL_MIN` from the environment.
pub(super) fn parallel_min() -> usize {
    static MIN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MIN.get_or_init(|| env_number("GRIDCRAFT_PARALLEL_MIN").unwrap_or(PARALLEL_MIN))
}

/// The count the environment variable `name` holds, if it is set to one (see [`count_from`]);
/// the callers read each variable once.
pub(crate) fn env_number(name: &str) -> Option<usize> {
    let raw = std::env::var_os(name)?;
    count_from(name, &raw.to_string_lossy())
}

/// `value`, the value of the environment variable `name`, read as a count by the rule a file's
/// thread count follows ([`read_count`]: digits after an optional `+`, spaces around them
/// allowed). A count too large for a `usize` is read as the largest, above every limit, so the
/// caller's limit applies to it as to any large count: the processors present for
/// `GRIDCRAFT_CALC_THREADS`, no level threaded for `GRIDCRAFT_PARALLEL_MIN`. Digits too many for
/// any count are read the same way, with a warning; a value that isn't a count is ignored, with a
/// warning. A warning names the variable and the value, cut short, and goes to the log: only the
/// desktop app installs a logger, so it shows in the desktop app's log, and `gridcraft-cli` and
/// the engine's and the XLSX reader's test runs show none.
pub(crate) fn count_from(name: &str, value: &str) -> Option<usize> {
    let (count, warning) = count_and_warning(name, value);
    if let Some(warning) = warning {
        log::warn!("{warning}");
    }
    count
}

/// What [`count_from`] reads `value` as, and the warning it logs.
pub(crate) fn count_and_warning(name: &str, value: &str) -> (Option<usize>, Option<String>) {
    match read_count(value) {
        WrittenCount::Within(n) => (Some(usize::try_from(n).unwrap_or(usize::MAX)), None),
        WrittenCount::Overflowing(_) => {
            let used = match name {
                "GRIDCRAFT_CALC_THREADS" => "the processors present are used",
                "GRIDCRAFT_PARALLEL_MIN" => "no level is calculated on worker threads",
                _ => "the largest count is used",
            };
            (Some(usize::MAX), Some(format!("{name} '{}' is above every limit; {used}", cut_for_warning(value))))
        }
        WrittenCount::NotACount => (None, Some(format!("{name} '{}' is not a count; it is ignored", cut_for_warning(value)))),
    }
}
