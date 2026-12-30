//! One background check at startup (and on Help ▸ Check for Updates…) and the modal prompt that
//! offers the new release: Update and Restart (direct self-update), Download or Later. The flow
//! itself is `craft_update::updater::Updater`; its dialogs run on the app's
//! [`DialogHost`](craft_ui::dialog::DialogHost).

use craft_ui::dialog::DialogResult;
use craft_update::stack_dialogs::{CheckChoice, UpdateCheckDialog, UpdatePromptDialog};
use craft_update::updater::{Action, Status, Updater};

use crate::SheetApp;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct Runtime {
    updater: Updater,
    /// The check at start was asked for; `tick` starts it with the context.
    startup: bool,
    /// Help ▸ Check for Updates… was chosen; the next `tick` starts it.
    manual: bool,
    /// The install progress message currently shown as a passive toast, if any.
    install_toast: Option<String>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self { updater: Updater::new(&crate::UPDATE_APP, VERSION), startup: false, manual: false, install_toast: None }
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
    // Take the manual flag even while installing, so it cannot go stale and
    // re-arm a check after the install finishes.
    let manual = std::mem::take(&mut rt.manual);
    if rt.updater.is_installing() || manual {
        // During an install, a check reports Installing without a network round trip,
        // so `tick` can move the install to Ready on the startup path too.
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
/// over the startup prompt. While an install runs the window stays closed so the workbook
/// remains editable; its progress is passive and the window returns for terminal outcomes
/// such as ready and install failure.
fn result_window_shows(status: &Status, prompt_open: bool, installing: bool) -> bool {
    !prompt_open && !installing && !matches!(status, Status::Idle | Status::Installing)
}

/// Shows install progress without a modal: refreshes the app's passive toast while an
/// install runs and removes it on the first non-installing frame, so terminal outcomes
/// are reported by the result window alone.
fn show_install_progress(app: &mut SheetApp, installing: bool, message: Option<String>) {
    if installing {
        // The updater clears its note when an install starts, so fall back to
        // this English key on every installing frame instead of reusing a stale
        // note; `widgets::toast` translates it through `language.tr_error`.
        let message = message.unwrap_or_else(|| "Installing update…".to_owned());
        let own = app.toast.as_ref().is_some_and(|(text, _)| app.updates_rt.install_toast.as_deref() == Some(text.as_str()));
        if app.updates_rt.install_toast.as_deref() != Some(message.as_str()) {
            app.updates_rt.install_toast = Some(message.clone());
        }
        if app.toast.is_none() || own {
            app.toast = Some((message, crate::now_ms()));
        }
    } else if let Some(previous) = app.updates_rt.install_toast.take()
        && app.toast.as_ref().is_some_and(|(text, _)| *text == previous)
    {
        app.toast = None;
    }
}

/// Presents one update state without touching the updater: closes the result
/// modal while installing, shows passive progress, and opens or feeds the
/// result window for every other reportable status. The prompt layer is left
/// to `Updater::run` (see `cancel_prompt_and_rerun`). Production `show`
/// supplies the real updater state; tests supply a simulated one, so the same
/// method decides what the user sees.
fn present_update_state(app: &mut SheetApp, ctx: &egui::Context, status: &Status, installing: bool, prompt_open: bool, message: Option<String>) {
    show_install_progress(app, installing, message.clone());
    // A quit choice (save or discard) stays alone: a Ready result window
    // must not reopen over it on every frame while it is answered.
    let quit_choice_open = app.dialog.as_ref().is_some_and(|d| d.name() == "saveChanges");
    if result_window_shows(status, prompt_open, installing) && !quit_choice_open {
        if !app.framework_dialogs.is_open::<UpdateCheckDialog>() {
            app.framework_dialogs.open(UpdateCheckDialog::new(VERSION));
        }
        if let Some(dialog) = app.framework_dialogs.get_mut::<UpdateCheckDialog>() {
            dialog.set_status(status.clone());
            dialog.set_installing(installing);
            dialog.set_message(message);
        }
    } else if app.framework_dialogs.is_open::<UpdateCheckDialog>() {
        cancel_result_window(app, ctx);
    }
}

/// Handles one `Updater::run` outcome: an offered URL opens, a close request quits.
fn handle_action(app: &mut SheetApp, ctx: &egui::Context, action: Action) {
    match action {
        Action::OpenUrl(url) => open_url(app, &url),
        // Quit closes every workbook window. The install helper starts once the app exits.
        Action::Close => app.request_quit(ctx),
        _ => {}
    }
}

/// Cancels an open update prompt and immediately lets `Updater::run` consume
/// the cancellation as Later: Later clears the prompt and any close request
/// without stopping the worker, and no consent is synthesized. `show` calls
/// this only while an install is active, so a prompt waiting on the user is
/// never dismissed here.
fn cancel_prompt_and_rerun(app: &mut SheetApp, ctx: &egui::Context, clean: bool) {
    if !app.framework_dialogs.is_open::<UpdatePromptDialog>() {
        return;
    }
    app.framework_dialogs.cancel::<UpdatePromptDialog>(ctx);
    let action = app.updates_rt.updater.run(&mut app.framework_dialogs, clean);
    handle_action(app, ctx, action);
}

/// Closes the result window programmatically and drains the queued cancellation at
/// once. Leaving it for the next frame's `take` would dismiss the updater's status
/// and erase a terminal outcome such as Ready or an install failure.
fn cancel_result_window(app: &mut SheetApp, ctx: &egui::Context) {
    app.framework_dialogs.cancel::<UpdateCheckDialog>(ctx);
    let _ = app.framework_dialogs.take::<UpdateCheckDialog>();
}

/// One frame of the update flow, before the dialog host runs: answers the result dialog closed in
/// the last pass, drives the startup prompt, and keeps the result dialog open and current while the
/// updater has something to report.
pub(crate) fn show(app: &mut SheetApp, ctx: &egui::Context) {
    let clean = update_clean(app);
    // Answered before the dialog is kept open below, so a dismissed outcome does not open again at once.
    match app.framework_dialogs.take::<UpdateCheckDialog>() {
        Some(DialogResult::Ok(CheckChoice::CheckNow | CheckChoice::CheckAgain)) => app.updates_rt.manual = true,
        Some(DialogResult::Ok(CheckChoice::RestartToUpdate)) => restart_to_update(app, ctx, clean),
        Some(DialogResult::Ok(CheckChoice::Update)) => {
            app.updates_rt.updater.request_install(clean);
        }
        Some(DialogResult::Ok(CheckChoice::Download)) => open_url(app, &crate::UPDATE_APP.releases_url()),
        // Closing the dialog dismisses the outcome it showed.
        Some(_) => dismiss_result_outcome(app),
        None => {}
    }
    let action = app.updates_rt.updater.run(&mut app.framework_dialogs, clean);
    handle_action(app, ctx, action);
    // `run` keeps the startup prompt modal while an install runs, so close it
    // only once the install is active.
    if app.updates_rt.updater.is_installing() {
        cancel_prompt_and_rerun(app, ctx, clean);
    }
    let updater = &app.updates_rt.updater;
    let (status, installing, message) = (updater.status().clone(), updater.is_installing(), updater.status_message());
    let prompt_open = updater.prompt_open();
    present_update_state(app, ctx, &status, installing, prompt_open, message);
}

/// Whether nothing would be lost by closing now: no unsaved workbook and no
/// in-flight draft. A background install must not commit or discard a cell or
/// text-box draft, in the active window or a parked one.
fn update_clean(app: &SheetApp) -> bool {
    !app.session.documents().iter().any(|d| d.is_dirty())
        && app.editor.is_none()
        && app.text_box_editor.is_none()
        && app.parked_window_with_draft().is_none()
}

/// Answers an explicit Restart to Update. A dirty Ready outcome consumes its
/// deferred close exactly once and enters the ordinary quit flow, so the
/// save-or-discard choice is cancelable and a Cancel leaves no restart armed
/// for a later save. Clean work keeps the single `Updater::run` close action;
/// any other status defers until the update is ready.
fn restart_to_update(app: &mut SheetApp, ctx: &egui::Context, clean: bool) {
    if !clean && matches!(app.updates_rt.updater.status(), Status::Ready) {
        let _ = app.updates_rt.updater.take_close(true);
        app.request_quit(ctx);
        return;
    }
    app.updates_rt.updater.restart_to_update();
}

/// Dismisses a result outcome, abandoning a deferred quit when the dismissed
/// outcome was Ready. `take_close(true)` only drains the outstanding restart
/// request (and stops pending saves); its return value is discarded, so no
/// quit is synthesized and the following `run` still uses the real clean
/// state. Non-Ready dismissals leave any close request untouched.
fn dismiss_result_outcome(app: &mut SheetApp) {
    let updater = &mut app.updates_rt.updater;
    if matches!(updater.status(), Status::Ready) {
        let _ = updater.take_close(true);
    }
    updater.dismiss_status();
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

    #[cfg(not(target_arch = "wasm32"))]
    fn ready_update_app() -> SheetApp {
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        app.updates_rt.updater = Updater::ready_for_tests(&crate::UPDATE_APP, VERSION, Release::default(), || Ok(()));
        app.updates_rt.updater.check_now();
        assert_eq!(app.updates_rt.updater.status(), &Status::Ready, "an installed update reports Ready");
        app.updates_rt.updater.restart_to_update();
        app
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn dismissing_ready_abandons_deferred_quit_but_explicit_restart_asks_to_quit() {
        let mut app = ready_update_app();
        assert!(!app.updates_rt.updater.take_close(false), "dirty work defers the pending close");
        app.framework_dialogs.open(UpdateCheckDialog::new(VERSION));
        app.framework_dialogs.cancel::<UpdateCheckDialog>(&egui::Context::default());
        show(&mut app, &egui::Context::default());
        assert_eq!(app.updates_rt.updater.status(), &Status::Idle, "dismissal clears the Ready outcome");
        assert!(!app.allow_close, "dismissal must not quit, even once clean");
        assert!(!app.updates_rt.updater.take_close(true), "dismissal abandoned the deferred close");
        let mut control = ready_update_app();
        assert!(!control.updates_rt.updater.take_close(false), "dirty work defers the pending close");
        assert_eq!(
            control.updates_rt.updater.run(&mut control.framework_dialogs, true),
            craft_update::updater::Action::Close,
            "an undismissed pending restart asks to quit once clean"
        );
        assert_eq!(control.updates_rt.updater.status(), &Status::Ready, "explicit restart does not dismiss Ready");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn unfinished_draft_shields_the_automatic_close_until_cancelled() {
        let mut app = ready_update_app();
        app.session.new_workbook();
        assert!(update_clean(&app), "a fresh workbook with no draft is clean");
        app.begin_edit(Some("unfinished".into()), false);
        assert!(app.editor.is_some(), "typing opens a real cell draft");
        let ctx = egui::Context::default();
        show(&mut app, &ctx);
        assert_eq!(app.editor.as_ref().map(|editor| editor.text.as_str()), Some("unfinished"), "the draft survives the pending restart unchanged");
        assert_eq!(app.session.active().map(|document| document.is_dirty()), Some(false), "the workbook stays clean while the draft is live");
        assert!(!app.allow_close, "a live draft defers the automatic close");
        app.cancel_edit();
        show(&mut app, &ctx);
        assert!(app.allow_close, "with the draft cancelled the next show requests close");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn explicit_dirty_restart_enters_the_cancelable_quit_and_arms_no_delayed_quit() {
        let mut app = ready_update_app();
        app.session.new_workbook();
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
        let clean = update_clean(&app);
        assert!(!clean, "the edited workbook is dirty");
        let ctx = egui::Context::default();
        restart_to_update(&mut app, &ctx, clean);
        assert!(app.dialog.as_ref().is_some_and(|d| d.name() == "saveChanges"), "dirty explicit restart asks about saving first");
        assert!(!app.allow_close, "the quit waits for the save-or-discard choice");
        show(&mut app, &ctx);
        assert!(app.dialog.as_ref().is_some_and(|d| d.name() == "saveChanges"), "the quit choice stays open on the next frame");
        assert!(!app.framework_dialogs.is_open::<UpdateCheckDialog>(), "the Ready dialog must not reopen over the quit choice");
        assert!(!app.allow_close, "the quit still waits for the choice");
        assert!(app.answer_save_changes(crate::SaveAnswer::Cancel, true, &ctx), "Cancel settles the question");
        assert!(!app.allow_close, "Cancel stops the quit");
        let cell = gridcraft_engine::core::CellRef::parse("A1").unwrap();
        assert_eq!(app.session.active().unwrap().wb.active().unwrap().input_text(cell), "42", "Cancel loses no data");
        assert_ne!(
            app.updates_rt.updater.run(&mut app.framework_dialogs, true),
            craft_update::updater::Action::Close,
            "the deferred close was consumed exactly once, so no later save restarts"
        );
    }

    #[test]
    fn result_window_shows_every_status_but_idle() {
        let shown = [
            Status::Checking,
            Status::UpToDate,
            Status::Failed("no network".into()),
            Status::Ready,
            Status::Managed,
            Status::Updated("0.2.0".into()),
            Status::InstallFailed("disk full".into()),
        ];
        for status in &shown {
            assert!(result_window_shows(status, false, false), "{status:?}");
            assert!(!result_window_shows(status, true, false), "{status:?} over the prompt");
            assert!(!result_window_shows(status, false, true), "{status:?} while installing");
        }
        assert!(!result_window_shows(&Status::Idle, false, false));
        assert!(!result_window_shows(&Status::Installing, false, false), "install progress is passive, not modal");
        assert!(!result_window_shows(&Status::Installing, false, true));
    }

    #[test]
    fn install_progress_is_independent_of_other_notifications() {
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        // A missing updater note falls back on every installing frame, without
        // reusing a note from an earlier frame.
        show_install_progress(&mut app, true, Some("Save or close your open work first".into()));
        show_install_progress(&mut app, true, None);
        assert_eq!(app.toast.as_ref().map(|(text, _)| text.as_str()), Some("Installing update…"));
        show_install_progress(&mut app, false, None);
        assert!(app.toast.is_none());
        show_install_progress(&mut app, true, Some("Installing update…".into()));
        assert_eq!(app.toast.as_ref().map(|(text, _)| text.as_str()), Some("Installing update…"));
        // A foreign notification is neither replaced nor cleared by progress.
        app.toast = Some(("Copied".into(), crate::now_ms()));
        show_install_progress(&mut app, true, Some("Installing update…".into()));
        assert_eq!(app.toast.as_ref().map(|(text, _)| text.as_str()), Some("Copied"));
        show_install_progress(&mut app, false, None);
        assert_eq!(app.toast.as_ref().map(|(text, _)| text.as_str()), Some("Copied"));
        app.toast = None;
        app.updates_rt.install_toast = None;
        // Progress clears itself on the terminal frame.
        show_install_progress(&mut app, true, Some("Installing update…".into()));
        assert_eq!(app.toast.as_ref().map(|(text, _)| text.as_str()), Some("Installing update…"));
        show_install_progress(&mut app, false, None);
        assert!(app.toast.is_none());
    }

    #[test]
    fn programmatic_result_cancellation_drains_immediately() {
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        app.framework_dialogs.open(UpdateCheckDialog::new(VERSION));
        assert!(app.framework_dialogs.is_open::<UpdateCheckDialog>());
        cancel_result_window(&mut app, &egui::Context::default());
        assert!(!app.framework_dialogs.is_open::<UpdateCheckDialog>());
        // The queued cancellation is already drained, so the next frame's take
        // cannot dismiss the updater's status.
        assert!(app.framework_dialogs.take::<UpdateCheckDialog>().is_none());
    }

    /// The simulated update state the harness presents after each real pass.
    #[derive(Clone)]
    struct SimulatedUpdate {
        status: Status,
        installing: bool,
        prompt_open: bool,
        message: Option<String>,
    }

    #[test]
    fn simulated_installation_keeps_the_workbook_editable_and_reports_terminals() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, crate::Services::default());
        app.use_prepared_fonts();
        let simulated = Rc::new(RefCell::new(SimulatedUpdate { status: Status::Installing, installing: true, prompt_open: true, message: None }));
        let presented = Rc::clone(&simulated);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                ctx.set_fonts(crate::theme::pinned_font_definitions());
                crate::theme::apply(ctx, false);
            })
            .build_ui_state(
                move |ui, app: &mut SheetApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                    // Present the simulated state through the same method `show`
                    // uses for the real updater, without touching the updater.
                    let state = presented.borrow().clone();
                    present_update_state(app, ui.ctx(), &state.status, state.installing, state.prompt_open, state.message);
                },
                app,
            );
        harness.run_steps(2);
        // The result modal is open before the simulated frame presents; prompt
        // cancellation is covered separately against the real updater.
        harness.state_mut().framework_dialogs.open(UpdateCheckDialog::new(VERSION));
        harness.run_steps(2);
        assert!(!harness.state().framework_dialogs.is_open::<UpdateCheckDialog>(), "install progress must not stay modal");
        assert_eq!(
            harness.state().toast.as_ref().map(|(text, _)| text.as_str()),
            Some("Installing update…"),
            "a missing updater note still shows passive progress"
        );
        let toast_rect = harness.ctx.memory(|memory| memory.area_rect(egui::Id::unique("toast"))).expect("the progress toast Area rendered");
        assert!(toast_rect.is_positive(), "the rendered toast has a content-sized rect");
        let toast_target = {
            let app = harness.state();
            let sh = app.session.active().unwrap().wb.active().unwrap();
            let rect = app.grid.rect.unwrap();
            let geo = crate::grid::Geo::new(sh, rect, app.view().scroll);
            let pos = toast_rect.center();
            assert!(toast_rect.contains(pos), "the click point lies inside the actual toast rect");
            let a1 = geo.cell_rect(sh, gridcraft_engine::core::CellRef::parse("A1").unwrap()).center();
            (geo.cell_at(sh, pos), pos, a1)
        };
        assert_ne!(
            toast_target.0,
            gridcraft_engine::core::CellRef::parse("A1").unwrap(),
            "the toast target is a cell other than the initial selection"
        );
        harness.input_mut().events.push(egui::Event::PointerMoved(toast_target.1));
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos: toast_target.1,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        harness.run_steps(2);
        assert_eq!(
            harness.state().session.active().map(|document| document.selection.active),
            Some(toast_target.0),
            "the passive progress toast must not intercept clicks on the cell beneath it"
        );
        let scroll_before = harness.state().view().scroll;
        harness.input_mut().events.push(egui::Event::PointerMoved(toast_target.1));
        harness.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(2);
        assert!(harness.state().view().scroll.y > scroll_before.y, "a wheel event over the toast scrolls the grid beneath it");
        if let Some(view) = harness.state_mut().view_mut() {
            view.scroll = scroll_before;
        }
        harness.input_mut().events.push(egui::Event::PointerMoved(toast_target.2));
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos: toast_target.2,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        harness.run_steps(2);
        assert_eq!(
            harness.state().session.active().map(|document| document.selection.active),
            Some(gridcraft_engine::core::CellRef::parse("A1").unwrap()),
            "selection returns to A1 for the edit below"
        );
        assert_eq!(harness.state().updates_rt.updater.status(), &Status::Idle, "simulated frames never update the real updater");
        assert!(!harness.state().updates_rt.manual, "installing must not re-arm a manual check");
        // Edit the selected cell through UI input while the install is presented.
        for text in ["4", "2"] {
            harness.input_mut().events.push(Event::Text(text.into()));
            harness.run_steps(2);
        }
        for pressed in [true, false] {
            harness.input_mut().events.push(Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        harness.run_steps(2);
        let cell = gridcraft_engine::core::CellRef::parse("A1").unwrap();
        assert_eq!(harness.state().session.active().unwrap().wb.active().unwrap().input_text(cell), "42");
        assert_eq!(harness.state().session.active().map(|document| document.is_dirty()), Some(true), "dirty work stays open during the install");
        // Ready: the result window returns and the progress is gone.
        *simulated.borrow_mut() = SimulatedUpdate { status: Status::Ready, installing: false, prompt_open: false, message: None };
        harness.run_steps(2);
        assert!(harness.state().framework_dialogs.is_open::<UpdateCheckDialog>(), "Ready reopens the result window");
        assert!(harness.state().toast.is_none(), "progress is removed on Ready");
        assert!(!harness.state().updates_rt.manual);
        // Install failure: the result window stays up with the failure, still no progress.
        *simulated.borrow_mut() =
            SimulatedUpdate { status: Status::InstallFailed("disk full".into()), installing: false, prompt_open: false, message: None };
        harness.run_steps(2);
        assert!(harness.state().framework_dialogs.is_open::<UpdateCheckDialog>(), "an install failure reopens the result window");
        assert!(harness.state().toast.is_none(), "progress is removed on failure");
        assert_eq!(harness.state().updates_rt.updater.status(), &Status::Idle, "simulated terminals never update the real updater");
    }

    #[test]
    fn cancelled_prompt_is_consumed_by_updater_run() {
        const NOTES_URL: &str = "https://github.com/storytold/gridcraft/releases/tag/v99.0.0";
        let pins = std::env::temp_dir().join(format!("gridcraft-test-missing-update-pins-{}.json", std::process::id()));
        let release = Release { tag: "v99.0.0".into(), html_url: NOTES_URL.into(), ..Default::default() };
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), crate::Services::default());
        app.updates_rt.updater =
            Updater::new(&crate::UPDATE_APP, VERSION).with_pins_path(&pins).with_source(Arc::new(move || Ok(Some(release.clone()))));
        app.run_or_alert("help.checkForUpdates", serde_json::json!({}));
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        app.before_input(&ctx);
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 600.0)).with_context(ctx).build_ui_state(
            |ui, app: &mut SheetApp| {
                tick(app, ui.ctx());
                show(app, ui.ctx());
                app.run_framework_dialogs(ui);
            },
            app,
        );
        let deadline = crate::monotonic_ms() + 5_000.0;
        while !harness.state().framework_dialogs.is_open::<UpdatePromptDialog>() {
            assert!(crate::monotonic_ms() < deadline, "the fake release did not open the prompt");
            std::thread::sleep(Duration::from_millis(5));
            harness.run();
        }
        assert!(harness.state().framework_dialogs.is_open::<UpdatePromptDialog>(), "the fake release opens the prompt");
        assert!(harness.state().updates_rt.updater.prompt_open(), "the updater still considers the prompt open");
        let clean = !harness.state().session.documents().iter().any(|document| document.is_dirty());
        let ctx = harness.ctx.clone();
        cancel_prompt_and_rerun(harness.state_mut(), &ctx, clean);
        assert!(!harness.state().framework_dialogs.is_open::<UpdatePromptDialog>(), "the helper closes the prompt");
        assert!(!harness.state().updates_rt.updater.prompt_open(), "the second run consumes the cancellation as Later");
        assert!(harness.state_mut().framework_dialogs.take::<UpdatePromptDialog>().is_none(), "no prompt cancellation is left queued");
        assert!(!harness.state().allow_close, "consuming Later must not quit");
        harness.run_steps(2);
        assert!(!harness.state().framework_dialogs.is_open::<UpdatePromptDialog>(), "the prompt does not resurrect on the following frame");
        assert!(!harness.state().updates_rt.updater.prompt_open());
        assert!(harness.state_mut().framework_dialogs.take::<UpdatePromptDialog>().is_none());
    }
}
