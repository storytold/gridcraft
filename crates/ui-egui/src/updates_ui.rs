//! One background check at startup (and on Help ▸ Check for Updates…) and the modal prompt that
//! offers the new release: Update and Restart (direct self-update), Download or Later. The flow
//! itself is `craft_update::updater::Updater`; its dialogs run on the app's
//! [`DialogHost`](craft_ui::dialog::DialogHost).

use craft_ui::dialog::DialogResult;
use craft_update::stack_dialogs::{CheckChoice, UpdateCheckDialog};
use craft_update::updater::{Action, Status, Updater};

use crate::SheetApp;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct Runtime {
    updater: Updater,
    /// The check at start was asked for; `tick` starts it with the context.
    startup: bool,
    /// Help ▸ Check for Updates… was chosen; the next `tick` starts it.
    manual: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self { updater: Updater::new(&crate::UPDATE_APP, VERSION), startup: false, manual: false }
    }
}

/// Ask for a check; the next frame's `tick` starts it. A manual one reports every outcome.
pub(crate) fn start(app: &mut SheetApp, manual: bool) {
    if manual {
        app.updates_rt.manual = true;
    } else {
        app.updates_rt.startup = true;
    }
}

pub(crate) fn tick(app: &mut SheetApp, ctx: &egui::Context) {
    let rt = &mut app.updates_rt;
    if std::mem::take(&mut rt.manual) {
        rt.updater.check_now();
    } else if rt.startup {
        rt.updater.check_at_start();
    }
    rt.updater.tick(ctx);
}

/// Starts the helper of a ready update; it installs once the process has exited.
pub(crate) fn start_pending_update(app: &mut SheetApp) {
    app.updates_rt.updater.start_pending_update();
}

/// Whether the check result window shows: for every status but idle (a requested check, and the
/// first start after an update, which reports that it installed or why it failed), and never
/// over the startup prompt.
fn result_window_shows(status: &Status, prompt_open: bool) -> bool {
    !prompt_open && !matches!(status, Status::Idle)
}

/// One frame of the update flow, before the dialog host runs: answers the result dialog closed in
/// the last pass, drives the startup prompt, and keeps the result dialog open and current while the
/// updater has something to report.
pub(crate) fn show(app: &mut SheetApp, ctx: &egui::Context) {
    // The close for a ready update waits until no workbook holds unsaved work.
    let clean = !app.session.documents().iter().any(|d| d.is_dirty());
    // Answered before the dialog is kept open below, so a dismissed outcome does not open again at once.
    match app.framework_dialogs.take::<UpdateCheckDialog>() {
        Some(DialogResult::Ok(CheckChoice::CheckNow | CheckChoice::CheckAgain)) => app.updates_rt.manual = true,
        // The next `run` asks the window to close once nothing is unsaved.
        Some(DialogResult::Ok(CheckChoice::RestartToUpdate)) => app.updates_rt.updater.restart_to_update(),
        Some(DialogResult::Ok(CheckChoice::Update)) => {
            app.updates_rt.updater.request_install(clean);
        }
        Some(DialogResult::Ok(CheckChoice::Download)) => open_url(app, &crate::UPDATE_APP.releases_url()),
        // Closing the dialog dismisses the outcome it showed.
        Some(_) => app.updates_rt.updater.dismiss_status(),
        None => {}
    }
    match app.updates_rt.updater.run(&mut app.framework_dialogs, clean) {
        Action::OpenUrl(url) => open_url(app, &url),
        // Quit closes every workbook window. The install helper starts once the app exits.
        Action::Close => app.request_quit(ctx),
        _ => {}
    }
    let updater = &app.updates_rt.updater;
    let shows = result_window_shows(updater.status(), updater.prompt_open());
    let (status, installing, message) = (updater.status().clone(), updater.is_installing(), updater.status_message());
    let dialogs = &mut app.framework_dialogs;
    if shows && !dialogs.is_open::<UpdateCheckDialog>() {
        dialogs.open(UpdateCheckDialog::new(VERSION));
    } else if !shows && dialogs.is_open::<UpdateCheckDialog>() {
        dialogs.cancel::<UpdateCheckDialog>(ctx);
    }
    if let Some(dialog) = dialogs.get_mut::<UpdateCheckDialog>() {
        dialog.set_status(status);
        dialog.set_installing(installing);
        dialog.set_message(message);
    }
}

fn open_url(app: &SheetApp, url: &str) {
    if let Some(open) = &app.services.open_url {
        open(url);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use craft_ui::dialog::StartupStage;
    use craft_update::{CheckError, release::Release, stack_dialogs::UpdatePromptDialog};
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui::{Event, Modifiers, PointerButton};
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    use super::*;

    fn pending_urls(output: &egui::FullOutput) -> Vec<&str> {
        output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The app's frame boundary: `before_input` runs the requests the passes made, as `raw_input_hook` does.
    fn next_frame(harness: &mut egui_kittest::Harness<'_, SheetApp>) {
        let ctx = harness.ctx.clone();
        harness.state_mut().before_input(&ctx);
    }

    #[test]
    fn manual_update_check_links_open_through_the_host() {
        const NOTES_URL: &str = "https://github.com/storytold/gridcraft/releases/tag/v99.0.0";
        const OTHER_URL: &str = "https://github.com/storytold/gridcraft/issues";
        let releases_url = crate::UPDATE_APP.releases_url();
        let pins = std::env::temp_dir().join(format!("gridcraft-test-missing-update-pins-{}.json", std::process::id()));
        let release = Release { tag: "v99.0.0".into(), html_url: NOTES_URL.into(), ..Default::default() };
        let failure = "test update service unavailable";
        let cases = [
            (Ok(Some(release)), Status::Idle, "What's New", NOTES_URL),
            (Err(CheckError::Failed(failure.into())), Status::Failed(failure.into()), releases_url.as_str(), releases_url.as_str()),
            (Err(CheckError::RateLimited), Status::RateLimited, releases_url.as_str(), releases_url.as_str()),
        ];

        for (answer, status, label, expected_url) in cases {
            let opened = Rc::new(RefCell::new(Vec::new()));
            let sink = Rc::clone(&opened);
            let services = crate::Services { open_url: Some(Box::new(move |url| sink.borrow_mut().push(url.to_owned()))), ..Default::default() };
            let mut app = SheetApp::new(gridcraft_engine::Session::new(), services);
            app.updates_rt.updater = Updater::new(&crate::UPDATE_APP, VERSION).with_pins_path(&pins).with_source(Arc::new(move || answer.clone()));
            app.run_or_alert("help.checkForUpdates", serde_json::json!({}));
            let ctx = egui::Context::default();
            crate::framework::install_headless(&ctx);
            app.before_input(&ctx);
            let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 600.0)).with_context(ctx).build_ui_state(
                |ui, app: &mut SheetApp| {
                    tick(app, ui.ctx());
                    show(app, ui.ctx());
                    ui.ctx().open_url(egui::OpenUrl::new_tab(expected_url));
                    ui.ctx().open_url(egui::OpenUrl::new_tab(OTHER_URL));
                    app.run_framework_dialogs(ui);
                },
                app,
            );

            let deadline = crate::monotonic_ms() + 5_000.0;
            while harness.query_by_label(label).is_none() {
                assert!(crate::monotonic_ms() < deadline, "the manual check did not show {label} for {status:?}");
                std::thread::sleep(Duration::from_millis(5));
                harness.run();
            }
            harness.run_steps(2);
            assert_eq!(harness.state().updates_rt.updater.status(), &status);
            let available = status == Status::Idle;
            assert_eq!(harness.state().framework_dialogs.is_open::<UpdatePromptDialog>(), available);
            assert_eq!(harness.state().framework_dialogs.is_open::<UpdateCheckDialog>(), !available);
            assert!(opened.borrow().is_empty());

            harness.state_mut().synthetic_pending = true;
            harness.get_by_label(label).click();
            harness.run();
            next_frame(&mut harness);
            assert!(opened.borrow().is_empty(), "synthetic input cannot open links: {status:?}");

            harness.state_mut().synthetic_pending = false;
            harness.get_by_label(label).click();
            harness.run();
            next_frame(&mut harness);
            assert_eq!(opened.borrow().as_slice(), [expected_url], "{status:?}");

            assert_eq!(pending_urls(harness.output()), [expected_url, OTHER_URL], "the platform's own URL commands are left in place");
            harness.run();
            next_frame(&mut harness);
            assert_eq!(opened.borrow().as_slice(), [expected_url], "the dialog link must not replay");

            if available {
                continue;
            }
            opened.borrow_mut().clear();
            let click_link = matches!(status, Status::Failed(_));
            if click_link {
                let pos = harness.get_by_role_and_label(Role::Link, label).rect().center();
                harness.input_mut().events.push(Event::PointerMoved(pos));
                harness.step();
                let pointer = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                harness.input_mut().events.push(pointer(true));
                harness.step();
                harness.input_mut().events.push(pointer(false));
            }
            // Open the queued prompt on the pass that closes the result, without clicking its link.
            let queued_release = Release { tag: "v99.0.0".into(), html_url: NOTES_URL.into(), ..Default::default() };
            harness.state_mut().framework_dialogs.enqueue(StartupStage::Update, UpdatePromptDialog::new(queued_release, VERSION, false));
            // Batch the real link release (if any) with the dialog's real OK action. Kittest's
            // queued node clicks would otherwise deliver each event in a separate frame.
            let (target_node, target_tree) = harness.get_by_role_and_label(Role::Button, "OK").accesskit_node().locate();
            harness.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_node,
                target_tree,
                data: None,
            }));
            harness.step();
            assert!(!harness.state().framework_dialogs.is_open::<UpdateCheckDialog>(), "OK closes the result in this pass");
            assert!(harness.state().framework_dialogs.is_open::<UpdatePromptDialog>(), "the queued prompt opens in the same pass");
            // The link click queued its request in that pass; it runs at the next frame boundary, as in the app.
            next_frame(&mut harness);
            let expected_calls = if click_link { vec![expected_url] } else { Vec::new() };
            assert_eq!(opened.borrow().as_slice(), expected_calls, "closing forwards only the actual link click: {status:?}");
            assert_eq!(pending_urls(harness.output()), [expected_url, OTHER_URL], "earlier URL commands stay pending even when the dialog closes");
            harness.run();
            next_frame(&mut harness);
            assert_eq!(opened.borrow().as_slice(), expected_calls, "close must not replay any link: {status:?}");
        }
    }

    #[test]
    fn result_window_shows_every_status_but_idle() {
        let shown = [
            Status::Checking,
            Status::UpToDate,
            Status::Failed("no network".into()),
            Status::Installing,
            Status::Ready,
            Status::Managed,
            Status::Updated("0.2.0".into()),
            Status::InstallFailed("disk full".into()),
        ];
        for status in &shown {
            assert!(result_window_shows(status, false), "{status:?}");
            assert!(!result_window_shows(status, true), "{status:?} over the prompt");
        }
        assert!(!result_window_shows(&Status::Idle, false));
    }
}
