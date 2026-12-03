//! Desktop spooler adapter. Discovery and submission never run on the UI thread.
use gridcraft_ui_egui::printing::{Destination, Discover, DiscoverPapers, Duplex, Paper, Printer, Settings, Submit};

/// Returns a printer-discovery closure that enumerates `craft_print::printers()` on a named background thread and sends the mapped list through a channel.
pub fn discover() -> Discover {
    Box::new(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("print-discovery".into()).spawn(move || {
            let printers = craft_print::printers().into_iter().map(Printer::from).collect();
            let _ = sender.send(printers);
        });
        receiver
    })
}

pub fn discover_papers() -> DiscoverPapers {
    Box::new(|queue| {
        let queue = queue.to_owned();
        let (sender, receiver) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("print-paper-discovery".into()).spawn(move || {
            let _ = sender.send(papers(&queue));
        });
        receiver
    })
}

#[cfg(windows)]
fn papers(queue: &str) -> Vec<Paper> {
    craft_print::printer_papers(queue)
        .into_iter()
        .map(|form| Paper {
            id: format!("{}x{}:{}", form.width, form.height, form.name),
            name: form.name,
            width: form.width,
            height: form.height,
            cups_media: None,
        })
        .collect()
}

#[cfg(unix)]
fn papers(queue: &str) -> Vec<Paper> {
    craft_print::cups::media_catalog(queue)
        .sizes
        .into_iter()
        .map(|size| Paper { id: size.key.clone(), name: size.label, width: size.width, height: size.height, cups_media: Some(size.key) })
        .collect()
}

#[cfg(not(any(windows, unix)))]
fn papers(_queue: &str) -> Vec<Paper> {
    Vec::new()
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

pub fn submit() -> Submit {
    Box::new(|bytes, settings: Settings, paper| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new().name("print-submit".into()).spawn(move || {
            let job = craft_print::Job {
                printer: match settings.destination {
                    Destination::Printer(name) => Some(name),
                    _ => None,
                },
                copies: settings.copies.clamp(1, 999),
                collate: settings.collate,
                duplex: settings.duplex.and_then(|value| match value {
                    Duplex::LongEdge => Some(craft_print::Duplex::LongEdge),
                    Duplex::ShortEdge => Some(craft_print::Duplex::ShortEdge),
                    Duplex::Off => Some(craft_print::Duplex::Off),
                    _ => None,
                }),
                grayscale: settings.grayscale,
                scaling: if paper.is_some() { craft_print::Scaling::Exact } else { craft_print::Scaling::ShrinkToFit },
                options: paper.and_then(|choice| choice.cups_media).into_iter().map(|key| ("media".into(), key)).collect(),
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
