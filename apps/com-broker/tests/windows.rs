//! Optional Windows acceptance resources are listed as skips, never empty passes.
use libtest_mimic::{Arguments, Trial};

#[cfg(windows)]
#[path = "windows/cases.rs"]
mod cases;

fn required(name: &str) -> Result<bool, String> {
    match std::env::var(name) {
        Err(std::env::VarError::NotPresent) => Ok(false),
        Ok(value) if value.is_empty() => Ok(false),
        Ok(value) if value == "1" => Ok(true),
        _ => Err(format!("{name} accepts only unset, empty, or 1")),
    }
}

fn registered(progid: &str) -> bool {
    cfg!(windows)
        && std::process::Command::new("reg.exe").args(["query", &format!(r"HKCR\{progid}\CLSID")]).output().is_ok_and(|out| out.status.success())
}

fn run() -> Result<(), String> {
    let args = Arguments::from_args();
    let com = registered("VBScript.RegExp") && registered("Scripting.Dictionary");
    let excel = cfg!(windows) && std::env::var("GRIDCRAFT_TEST_RUNNING_EXCEL").as_deref() == Ok("1");
    let file = cfg!(windows)
        && std::env::var_os("GRIDCRAFT_TEST_COM_FILE").is_some_and(|p| std::path::Path::new(&p).is_file())
        && std::env::var("GRIDCRAFT_TEST_COM_FILE_PROGID").is_ok_and(|p| !p.is_empty());
    let resources = [
        ("GRIDCRAFT_WINDOWS_COM_REQUIRED", com, "Windows with registered VBScript.RegExp and Scripting.Dictionary"),
        ("GRIDCRAFT_EXCEL_REQUIRED", excel, "Windows with an already-running Excel instance and GRIDCRAFT_TEST_RUNNING_EXCEL=1"),
        ("GRIDCRAFT_COM_FILE_REQUIRED", file, "Windows with GRIDCRAFT_TEST_COM_FILE and GRIDCRAFT_TEST_COM_FILE_PROGID"),
    ];
    for (variable, available, reason) in resources {
        if required(variable)? && !available {
            return Err(format!("{variable}=1 but this run lacks {reason}"));
        }
    }
    let names = [
        "real_windows_regexp_through_the_isolated_broker",
        "real_windows_indexed_putref_and_nothing",
        "real_windows_getobject_active_excel",
        "real_windows_getobject_file_moniker",
    ];
    #[cfg(windows)]
    let bodies: [fn(); 4] = [
        cases::real_windows_regexp_through_the_isolated_broker,
        cases::real_windows_indexed_putref_and_nothing,
        cases::real_windows_getobject_active_excel,
        cases::real_windows_getobject_file_moniker,
    ];
    let availability = [com, com, excel, file];
    let mut tests = Vec::new();
    for (index, name) in names.into_iter().enumerate() {
        let available = availability[index];
        if !available {
            let (_, _, reason) = resources[if index < 2 { 0 } else { index - 1 }];
            eprintln!("SKIP {name}: requires {reason}");
        }
        tests.push(
            Trial::test(name, move || {
                #[cfg(windows)]
                {
                    bodies[index]();
                    Ok(())
                }
                #[cfg(not(windows))]
                {
                    Err("requires Windows".into())
                }
            })
            .with_ignored_flag(!available),
        );
    }
    libtest_mimic::run(&args, tests).exit();
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Windows acceptance setup: {error}");
        std::process::exit(2);
    }
}
