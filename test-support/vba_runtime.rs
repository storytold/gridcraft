//! Native VBA cases use a real test runner so absent resources are listed as skips.
use libtest_mimic::{Arguments, Completion, Conclusion, Trial};
use std::path::{Path, PathBuf};

pub struct Case {
    pub name: &'static str,
    pub body: fn(),
    pub resources: &'static [&'static str],
}

macro_rules! cases {
    ($out:expr; $($name:ident => [$($resource:literal),* $(,)?]),* $(,)?) => {
        $( $out.push(crate::vba_runtime_tests::Case {
            name: concat!(module_path!(), "::", stringify!($name)),
            body: $name,
            resources: &[$($resource),*],
        }); )*
    };
}
pub(crate) use cases;

fn required(value: Option<&std::ffi::OsStr>) -> Result<bool, String> {
    match value {
        None => Ok(false),
        Some(value) if value.is_empty() => Ok(false),
        Some(value) if value == "1" => Ok(true),
        _ => Err("GRIDCRAFT_VBA_REQUIRED accepts only unset, empty, or 1".into()),
    }
}

fn executable(path: &Path) -> bool {
    #[cfg(windows)]
    if path.extension().is_none() && path.with_extension("exe").is_file() {
        return true;
    }
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resource(name: &str) -> Result<(), String> {
    let value = std::env::var_os(name).filter(|value| !value.is_empty()).ok_or_else(|| format!("{name} is unset or empty"))?;
    let path = PathBuf::from(value);
    let available = match name {
        "GRIDCRAFT_TEST_VBA" | "GRIDCRAFT_TEST_COM_BROKER" => {
            if path.components().count() == 1 && !path.is_absolute() {
                std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| executable(&dir.join(&path))))
            } else {
                executable(&path)
            }
        }
        "GRIDCRAFT_TEST_FRM_FRX_DIR" => path.join("NativeContainer.frm").is_file() && path.join("NativeContainer.frx").is_file(),
        _ => path.is_file(),
    };
    if available { Ok(()) } else { Err(format!("{name} does not identify an available test resource: {}", path.display())) }
}

pub fn run(cases: Vec<Case>) -> Result<Conclusion, String> {
    let required = required(std::env::var_os("GRIDCRAFT_VBA_REQUIRED").as_deref())?;
    // The outer runner selects the group. Its filter/exact/ignored options must
    // not hide the individual cases or make a required CI group execute none.
    let args = Arguments {
        filter: std::env::var("GRIDCRAFT_VBA_TEST_FILTER").ok().filter(|value| !value.is_empty()),
        test_threads: Some(3),
        ..Default::default()
    };
    let tests = cases
        .into_iter()
        .map(|case| {
            Trial::ignorable_test(case.name, move || {
                let missing = resource("GRIDCRAFT_TEST_VBA").and_then(|()| case.resources.iter().try_for_each(|name| resource(name))).err();
                if let Some(reason) = missing {
                    if required {
                        return Err(format!("GRIDCRAFT_VBA_REQUIRED=1; {reason}").into());
                    }
                    return Ok(Completion::ignored_with(reason));
                }
                (case.body)();
                Ok(Completion::Completed)
            })
        })
        .collect();
    let conclusion = libtest_mimic::run(&args, tests);
    if required && conclusion.num_passed == 0 && !conclusion.has_failed() {
        return Err("GRIDCRAFT_VBA_REQUIRED=1 but no VBA runtime case ran; check GRIDCRAFT_VBA_TEST_FILTER".into());
    }
    Ok(conclusion)
}

#[cfg(test)]
mod tests {
    use super::required;
    use std::ffi::OsStr;

    #[test]
    fn optional_resources_cannot_be_made_optional_by_a_misspelled_required_value() {
        assert!(!required(None).unwrap());
        assert!(!required(Some(OsStr::new(""))).unwrap());
        assert!(required(Some(OsStr::new("1"))).unwrap());
        for value in ["0", "true", "yes", " 1", "1 "] {
            assert!(required(Some(OsStr::new(value))).unwrap_err().contains("GRIDCRAFT_VBA_REQUIRED"));
        }
    }
}
