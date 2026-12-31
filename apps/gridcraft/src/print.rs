//! Desktop spooler adapter. Discovery and submission never run on the UI thread.
use gridcraft_ui_egui::printing::{Destination, Discover, Duplex, Printer, Properties, Settings, Submit};

/// Returns a printer-discovery closure that enumerates `craft_print::printers()` on a named background thread and sends the mapped list through a channel.
pub fn discover() -> Discover {
    Box::new(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("print-discovery".into()).spawn(move || {
            let printers = craft_print::printers().into_iter().map(Printer::from).collect();
            let _ = sender.send(printers);
        });
        if let Err(error) = spawned {
            log::error!("could not start printer discovery: {error}");
        }
        receiver
    })
}

// Keep submission workers reachable until normal app shutdown; dropping a JoinHandle would
// let process exit kill PowerShell/CUPS before it hands the job to the spooler.
static JOBS: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(Vec::new());

pub fn finish_pending_jobs() {
    let workers = std::mem::take(&mut *JOBS.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    for worker in workers {
        if worker.join().is_err() {
            log::error!("the print worker stopped unexpectedly during shutdown");
        }
    }
}

/// What the user chose in a printer driver's own dialog, for the next job to that printer. Kept
/// for this run only; craft-print does not save it as the printer's defaults.
static DRIVER_SETTINGS: std::sync::Mutex<Option<craft_print::DriverSettings>> = std::sync::Mutex::new(None);

/// The kept driver settings, when they were chosen for `printer`.
fn driver_settings_for(printer: Option<&str>) -> Option<craft_print::DriverSettings> {
    let kept = DRIVER_SETTINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    kept.as_ref().filter(|settings| Some(settings.printer()) == printer).cloned()
}

/// Opens a printer's own settings dialog on a named worker thread (Windows only; `None`
/// elsewhere, so the Print page shows no Properties… button). A dialog that changed nothing keeps
/// what was chosen before.
pub fn properties() -> Option<Properties> {
    if !craft_print::HAS_DRIVER_SETTINGS_DIALOG {
        return None;
    }
    Some(Box::new(|printer: &str| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let printer = printer.to_owned();
        let spawned = std::thread::Builder::new().name("print-properties".into()).spawn({
            let sender = sender.clone();
            move || {
                let mut job = craft_print::Job {
                    printer: Some(printer.clone()),
                    title: "GridCraft document".into(),
                    driver_settings: driver_settings_for(Some(&printer)),
                    ..Default::default()
                };
                let outcome = craft_print::driver_settings_dialog(&mut job, None).map_err(|error| error.to_string()).inspect(|&changed| {
                    if changed {
                        *DRIVER_SETTINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = job.driver_settings.take();
                    }
                });
                let _ = sender.send(outcome);
            }
        });
        if let Err(error) = spawned {
            let _ = sender.send(Err(error.to_string()));
        }
        receiver
    }))
}

pub fn submit() -> Submit {
    Box::new(|bytes, settings: Settings| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new().name("print-submit".into()).spawn(move || {
            let printer = match settings.destination {
                Destination::Printer(name) => Some(name),
                _ => None,
            };
            let job = craft_print::Job {
                driver_settings: driver_settings_for(printer.as_deref()),
                printer,
                copies: settings.copies.clamp(1, 999),
                collate: settings.collate,
                duplex: settings.duplex.and_then(|value| match value {
                    Duplex::LongEdge => Some(craft_print::Duplex::LongEdge),
                    Duplex::ShortEdge => Some(craft_print::Duplex::ShortEdge),
                    Duplex::Off => Some(craft_print::Duplex::Off),
                    _ => None,
                }),
                grayscale: settings.grayscale,
                scaling: craft_print::Scaling::ShrinkToFit,
                title: "GridCraft document".into(),
                ..Default::default()
            };
            let _ = sender.send(craft_print::submit(&bytes, &job).map_err(|error| error.to_string()));
        });
        if let Ok(worker) = worker {
            let mut jobs = JOBS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            jobs.retain(|job| !job.is_finished());
            jobs.push(worker);
        }
        receiver
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shutdown_waits_for_pending_submission_workers() {
        let (release, wait) = std::sync::mpsc::channel();
        let (completed, completion) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            wait.recv().unwrap();
            completed.send(()).unwrap();
        });
        JOBS.lock().unwrap().push(worker);
        let shutdown = std::thread::spawn(finish_pending_jobs);
        assert!(completion.try_recv().is_err(), "the print worker is still pending");
        release.send(()).unwrap();
        shutdown.join().unwrap();
        completion.recv().unwrap();
        assert!(JOBS.lock().unwrap().is_empty(), "workers were joined before shutdown returned");
    }
}
