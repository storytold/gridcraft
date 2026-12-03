//! Desktop spooler adapter. Discovery and submission never run on the UI thread.
use gridcraft_ui_egui::printing::{Destination, Discover, DiscoverPapers, Duplex, Paper, Printer, Settings, Submit};

#[cfg(all(test, windows))]
mod windows_paper_qa;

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
    craft_print::windows_paper_choices(queue)
        .into_iter()
        .map(|choice| Paper {
            id: choice.form.as_ref().map_or_else(
                || format!("size:{}x{}:{}", choice.paper.width, choice.paper.height, choice.paper.name),
                |form| format!("form:{}", form.id()),
            ),
            name: choice.paper.name,
            width: choice.paper.width,
            height: choice.paper.height,
            cups_media: None,
            windows_form: choice.form,
        })
        .collect()
}

#[cfg(unix)]
fn papers(queue: &str) -> Vec<Paper> {
    craft_print::cups::media_catalog(queue)
        .sizes
        .into_iter()
        .map(|size| Paper {
            id: size.key.clone(),
            name: size.label,
            width: size.width,
            height: size.height,
            cups_media: Some(size.key),
            windows_form: None,
        })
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
            let explicit_paper = paper.is_some();
            let (windows_form, cups_media) = paper.map(|choice| (choice.windows_form, choice.cups_media)).unwrap_or_default();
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
                scaling: if explicit_paper { craft_print::Scaling::Exact } else { craft_print::Scaling::ShrinkToFit },
                options: cups_media.into_iter().map(|key| ("media".into(), key)).collect(),
                title: "GridCraft document".into(),
                ..Default::default()
            };
            let result = match windows_form {
                Some(form) => craft_print::submit_to_windows_form(&bytes, &job, &form),
                None => craft_print::submit(&bytes, &job),
            };
            let _ = sender.send(result.map_err(|error| error.to_string()));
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

#[cfg(all(test, target_os = "linux"))]
mod cups_paper_qa {
    use super::*;
    use std::{
        os::unix::fs::FileTypeExt as _,
        path::PathBuf,
        thread::sleep,
        time::{Duration, Instant},
    };

    use gridcraft_ui_egui::{Services, SheetApp};
    use serde_json::json;

    #[test]
    fn selected_queue_legal_paper_and_page_range_reach_the_private_cups_file() {
        if std::env::var("GRIDCRAFT_PRIVATE_CUPS").as_deref() != Ok("1") {
            return;
        }
        let socket = PathBuf::from(std::env::var_os("CUPS_SERVER").unwrap());
        assert!(socket.starts_with("/run/cups") || socket.starts_with("/var/spool/cups"));
        assert!(socket.ends_with("socket/cups.sock"));
        assert!(socket.parent().unwrap().parent().unwrap().file_name().unwrap().to_string_lossy().starts_with("craft-print-acceptance."));
        assert!(std::fs::metadata(socket).unwrap().file_type().is_socket());
        let queue = "craft-print-capture";
        let requested_paper = std::env::var("GRIDCRAFT_TEST_PAPER").unwrap();
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(
            session,
            Services { printers: Some(discover()), printer_papers: Some(discover_papers()), print_native: Some(submit()), ..Default::default() },
        );
        app.run("cell.set", json!({"cell":"A1","input":"Paper form first page"})).unwrap();
        app.run("cell.set", json!({"cell":"A20","input":"Paper form selected page"})).unwrap();
        app.run("pageLayout.pageSetup", json!({"paper":"Letter","rowBreaks":[10]})).unwrap();
        app.run("ui.printSettings", json!({"refresh":true})).unwrap();
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            app.poll_printing(&ctx);
            let settings = app.run("ui.printSettings", json!({})).unwrap();
            if settings["printer"] == queue && settings["papersLoading"] == false {
                let papers = settings["papers"].as_array().unwrap();
                let left = papers.iter().find(|paper| paper["id"] == "qa_left_8.5x14in").expect("left-feed form");
                let right = papers.iter().find(|paper| paper["id"] == "qa_right_8.5x14in").expect("right-feed form");
                assert_ne!(left["name"], right["name"]);
                for paper in [left, right] {
                    assert!((paper["width"].as_f64().unwrap() - 612.0).abs() < 1.0);
                    assert!((paper["height"].as_f64().unwrap() - 1008.0).abs() < 1.0);
                }
                break;
            }
            assert!(Instant::now() < deadline, "Legal was not discovered on the private queue: {settings}");
            sleep(Duration::from_millis(40));
        }
        let picked = app.run("ui.printSettings", json!({"printer":queue,"paper":requested_paper,"from":2,"to":2})).unwrap();
        assert_eq!(picked["paper"], requested_paper);
        app.run("ui.printSubmit", json!({})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            app.poll_printing(&ctx);
            let settings = app.run("ui.printSettings", json!({})).unwrap();
            if !app.printing.busy() {
                assert_eq!(settings["status"], "submitted", "{settings}");
                println!("GRIDCRAFT_RECEIPT={}", settings["detail"].as_str().unwrap());
                break;
            }
            assert!(Instant::now() < deadline, "the print submission did not finish");
            sleep(Duration::from_millis(40));
        }
        let preview = app.run("file.printPreview", json!({})).unwrap();
        assert_eq!(preview["pageList"][0]["height"], 792.0);
    }
}
