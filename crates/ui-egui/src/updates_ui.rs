//! One background check at startup (and on Help ▸ Check for Updates…) and the modal prompt that
//! offers the new release: Update and Restart (direct self-update), Download or Later. The flow
//! itself is `craft_update::updater::Updater`; its dialogs run on the app's
//! [`DialogHost`](craft_ui::dialog::DialogHost).

use craft_ui::dialog::DialogResult;
use craft_ui::runtime::env::{Label, WordTemplate};
use craft_update::stack_dialogs::{CheckChoice, UpdateCheckDialog, UpdateWords};
use craft_update::updater::{Action, Status, Updater};

use crate::{SheetApp, i18n::Language};

thread_local! {
    static UPDATE_LANGUAGE: std::cell::Cell<Language> = const { std::cell::Cell::new(Language::En) };
}

/// Translates the shared updater UI using the language of the window drawing it.
fn translate_update(text: &str, args: &[(&str, &str)]) -> String {
    UPDATE_LANGUAGE.with(|language| craft_update::translate::fill(language.get().tr(text), args))
}

fn update_words(language: Language) -> UpdateWords {
    let mut words = UpdateWords::default();
    words.available_title = Label::Static(language.tr("Update available"));
    words.available_message = WordTemplate::new(language.tr("{app} {version} is available. You have {running}."));
    words.update_and_restart = Label::Static(language.tr("Update and Restart"));
    words.restart_to_update = Label::Static(language.tr("Restart to Update"));
    words.save_and_update = Label::Static(language.tr("Save and Update"));
    words.saving = Label::Static(language.tr("Saving your work…"));
    words.download = Label::Static(language.tr("Download"));
    words.later = Label::Static(language.tr("Later"));
    words.whats_new = Label::Static(language.tr("What's New"));
    words.releases_listed = Label::Static(language.tr("All releases are listed at"));
    words.version_line = WordTemplate::new(language.tr("v{running} - {version}"));
    words.by_developer = WordTemplate::new(language.tr("by {developer}"));
    words.installing = Label::Static(language.tr("Installing…"));
    words.check_title = Label::Static(language.tr("Check for Updates"));
    words.checking = Label::Static(language.tr("Checking for updates…"));
    words.up_to_date = WordTemplate::new(language.tr("{app} {running} is the newest version."));
    words.failed = Label::Static(language.tr("The update check failed."));
    words.rate_limited = Label::Static(language.tr("GitHub's request limit was reached. Try again later."));
    words.check_again = Label::Static(language.tr("Check Again"));
    words.check_now = Label::Static(language.tr("Check Now"));
    words.not_checked = Label::Static(language.tr("Updates have not been checked yet."));
    words.cannot_auto_update = Label::Static(language.tr("Cannot auto-update this installation type. Please download manually."));
    words.release_notes = Label::Static(language.tr("Release Notes"));
    words.ready_after_exit = WordTemplate::new(language.tr("Update ready. Close {app} to install it."));
    words.ready_installed = WordTemplate::new(language.tr("The update is installed. Close {app} to finish; it restarts by itself."));
    words.managed = WordTemplate::new(language.tr("{app} follows the version chosen in the launcher, so it does not update itself."));
    words.updated = WordTemplate::new(language.tr("{app} updated to {version}."));
    words.install_failed = WordTemplate::new(language.tr("The update could not be installed: {reason}"));
    words
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct Runtime {
    updater: Updater,
    /// The check at start was asked for; `tick` starts it with the context.
    startup: bool,
    /// Help ▸ Check for Updates… was chosen; the next `tick` starts it.
    manual: bool,
    /// Language used to construct the open result dialog.
    dialog_language: Option<Language>,
    /// Ignore the cancel result generated when replacing that dialog after a language change.
    replacing_dialog: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            updater: Updater::new(&crate::UPDATE_APP, VERSION).with_translator(translate_update),
            startup: false,
            manual: false,
            dialog_language: None,
            replacing_dialog: false,
        }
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

fn result_dialog_needs_reopen(shows: bool, is_open: bool, dialog_language: Option<Language>, language: Language) -> bool {
    shows && is_open && dialog_language != Some(language)
}

fn is_replacement_cancel<T>(result: &Option<DialogResult<T>>, replacing: bool) -> bool {
    replacing && matches!(result, Some(DialogResult::Cancel))
}

/// One frame of the update flow, before the dialog host runs: answers the result dialog closed in
/// the last pass, drives the startup prompt, and keeps the result dialog open and current while the
/// updater has something to report.
pub(crate) fn show(app: &mut SheetApp, ctx: &egui::Context) {
    // Framework-owned updater dialogs draw after this function returns. Keep the current
    // language available to their translator until the next frame refreshes it.
    UPDATE_LANGUAGE.set(app.ui.language);
    // The close for a ready update waits until no workbook holds unsaved work.
    let clean = !app.session.documents().iter().any(|d| d.is_dirty());
    // Answered before the dialog is kept open below, so a dismissed outcome does not open again at once.
    let result = app.framework_dialogs.take::<UpdateCheckDialog>();
    let replacing_dialog = std::mem::take(&mut app.updates_rt.replacing_dialog);
    if is_replacement_cancel(&result, replacing_dialog) {
        // A language switch closed the old instance; updater status below repopulates the new one.
    } else {
        match result {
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
    if result_dialog_needs_reopen(shows, dialogs.is_open::<UpdateCheckDialog>(), app.updates_rt.dialog_language, app.ui.language) {
        app.updates_rt.replacing_dialog = dialogs.cancel::<UpdateCheckDialog>(ctx);
    }
    if shows && !dialogs.is_open::<UpdateCheckDialog>() {
        dialogs.open(UpdateCheckDialog::new(VERSION).words(update_words(app.ui.language)));
        app.updates_rt.dialog_language = Some(app.ui.language);
    } else if !shows && dialogs.is_open::<UpdateCheckDialog>() {
        dialogs.cancel::<UpdateCheckDialog>(ctx);
        app.updates_rt.dialog_language = None;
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
    use super::*;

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

    #[test]
    fn open_result_dialog_reopens_when_the_interface_language_changes() {
        assert!(result_dialog_needs_reopen(true, true, Some(Language::Ru), Language::En));
        assert!(!result_dialog_needs_reopen(true, true, Some(Language::Ru), Language::Ru));
        assert!(!result_dialog_needs_reopen(true, false, Some(Language::Ru), Language::En));
        assert!(!result_dialog_needs_reopen(false, true, Some(Language::Ru), Language::En));
    }

    #[test]
    fn replacing_a_dialog_discards_only_its_generated_cancel() {
        assert!(is_replacement_cancel::<CheckChoice>(&Some(DialogResult::Cancel), true));
        assert!(!is_replacement_cancel::<CheckChoice>(&Some(DialogResult::Cancel), false));
        assert!(!is_replacement_cancel(&Some(DialogResult::Ok(CheckChoice::CheckNow)), true));
    }
}
