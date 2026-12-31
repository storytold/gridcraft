//! GridCraft desktop app.
//!
//! Usage: `gridcraft [--control <port> [--control-token <token>] [--automation-read-root <dir>]
//! [--automation-write-root <dir>]] [--sample <name>] [--region <tag>] [files…]`
//!
//! `--region <tag>` (or `--region=<tag>`) overrides the saved format region for this launch
//! before the first workbook recalculation. Native windows normally use the system region.
//! This choice is independent of interface language and does not change canonical command input.
//!
//! `--control <port>` (or `GRIDCRAFT_CONTROL_PORT`) serves the framework's loopback control server
//! for the whole run (`craft_automation::server`, the one agents reach through the ArtCraft
//! Launcher's switch): `{"id":1,"method":"ui.inspect","params":{}}` → `{"id":1,"ok":true,"result":…}`,
//! after the challenge handshake with the token in `agent-control.token` in the settings folder
//! (or `--control-token` / `GRIDCRAFT_CONTROL_TOKEN`, 64 hex characters). Its file commands are
//! confined to the agent folders, or to the automation roots given. See `gridcraft_ui_egui::control`
//! and `docs/control-protocol.md` for the methods.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod app_dirs;
#[cfg(target_os = "macos")]
mod apple_events;
// The build channel's own parser and icon-path tests (build.rs compiles the same file by path).
#[cfg(test)]
mod build_channel;
mod build_flavor;
#[cfg(any(target_os = "windows", target_os = "macos", test))]
mod graphics;
mod launch_profile;
mod logging;
#[cfg(target_os = "macos")]
mod native_menu;
mod nightly_session;
mod opener;
mod print;
mod process_identity;
mod profile_root;
mod start_failure;
mod user_name;

use std::cell::RefCell;
use std::rc::Rc;

use gridcraft_engine::{DEFAULT_USER_NAME, Session};
use gridcraft_ui_egui::doc_windows::DocWindows;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;

/// The app, its native window per workbook window, and (macOS) the menu bar and Finder events.
/// The session record and its notice flag are only meaningful in the nightly channel.
struct App {
    app: SheetApp,
    windows: DocWindows,
    #[cfg(target_os = "macos")]
    menu: Option<native_menu::NativeMenu>,
    #[cfg(target_os = "macos")]
    apple_events: fmv_macos_events::Inbox,
    /// The Nightly session record, shared with the exit hook and the return path.
    nightly: nightly_session::Shared,
    /// Whether this window already told the user the previous session did not finish.
    nightly_notice_shown: bool,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        {
            if self.menu.is_none() && std::env::var_os("GRIDCRAFT_NO_NATIVE_MENU").is_none() {
                self.menu = Some(native_menu::NativeMenu::install(ctx));
            }
            if let Some(m) = &mut self.menu {
                m.poll(&mut self.app, ctx, self.windows.focused_viewport());
            }
            apple_events::poll(&self.apple_events, &mut self.app, ctx);
        }
        // While input an agent sent is being applied, the passes run with the agent folders.
        let windows = &mut self.windows;
        self.app.with_agent_input(|app| {
            app.logic(ctx);
            windows.logic(app, ctx);
            app.close_path(ctx);
        });
    }
    /// Forwards raw input to the shared app, then opens every non-empty dropped file path as a workbook.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.app.raw_input_hook(ctx, raw);
        self.app.before_input(ctx);
        // Files dropped on the window open as workbooks.
        for f in std::mem::take(&mut raw.dropped_files) {
            if let Some(p) = f.path().to_str().map(str::to_string).filter(|p| !p.is_empty()) {
                self.app.open_path(&p);
            }
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        gridcraft_ui_egui::framework::before_ui(ui.ctx(), &*frame);
        let windows = &mut self.windows;
        self.app.with_agent_input(|app| windows.show(app, ui));
    }
    fn on_exit(&mut self) {
        print::finish_pending_jobs();
        save_prefs(&self.app);
        // A ready update installs once the process has exited. The macOS exit below skips
        // dropping the app, so the helper is started here. A nightly has no updater at all.
        if gridcraft_ui_egui::channel::stable_services_allowed() {
            self.app.start_pending_update();
        }
        // The Nightly session record is finished here: every way of quitting reaches `on_exit`,
        // and on macOS AppKit's terminate ends the process right after it, so nothing after
        // `eframe::run_native` can run there. `finish_once` makes the later call a no-op.
        nightly_session::finish_once(&self.nightly, self.nightly_notice_shown);
        // macOS (#117): end the process here, before eframe tears the window down. AccessKit's
        // macOS adapter subclasses the window's content view and restores its class on teardown;
        // AppKit's Touch Bar support observes that view (KVO), so in the next display cycle
        // `-[_NSTouchBarFinderObservation invalidate]` throws "not registered" and the quit ends
        // in a crash report. eframe calls `on_exit` on every way of quitting (Quit/⌘Q, the Dock,
        // the close button, `app.quit`), and nothing after it is needed: the preferences are
        // saved and the log file is unbuffered. eframe does the same when it doesn't
        // run-and-return. `on_exit` only runs once the app exists, never on a failed start.
        #[cfg(target_os = "macos")]
        std::process::exit(0);
    }
}

/// The settings folder: the validated nightly profile, else the platform's own folder
/// (`app_dirs`). Every writer of user state goes through it.
fn config_dir() -> Option<std::path::PathBuf> {
    app_dirs::config_dir()
}

/// Agents in the open window (`gridcraft_ui_egui::agents`): while the ArtCraft Launcher's switch
/// names GridCraft, the window serves agents on loopback and publishes the connection in its
/// settings folder, where `gridcraft-cli mcp` finds it. A connection file a crashed run left is
/// removed first. `settings` false (`GRIDCRAFT_NO_PREFS`) reads and saves no agent settings.
fn agents_for(ctx: &egui::Context, settings: bool) -> gridcraft_ui_egui::agents::Agents {
    use gridcraft_mcp::agents::{LAUNCHER_APP_ID, read_settings, write_settings};
    let dir = config_dir().filter(|_| settings);
    if let Some(dir) = &dir {
        craft_control::agents::remove_stale_connection(dir);
    }
    let switch = craft_control::agents::AgentSwitch::watch(LAUNCHER_APP_ID, {
        let ctx = ctx.clone();
        move || ctx.request_repaint()
    });
    let save_dir = dir.clone();
    let save: gridcraft_ui_egui::agents::SaveFn = Box::new(move |s| match &save_dir {
        Some(d) => write_settings(d, s).map_err(|e| format!("couldn't save the agent settings in {}: {e}", d.display())),
        None => Err("this run keeps no settings (GRIDCRAFT_NO_PREFS)".into()),
    });
    let saved = dir.as_deref().map(read_settings).unwrap_or_default();
    let version = format!("GridCraft {}", env!("GRIDCRAFT_BUILT_VERSION"));
    gridcraft_ui_egui::agents::Agents::new(dir, version, switch, saved, save)
}

/// The `--control` server bound before the window opens.
struct LaunchControl {
    listener: std::net::TcpListener,
    token: String,
    /// The roots the launch named, if any (otherwise the agent folders apply).
    folders: Option<craft_control::agents::AgentFolders>,
}

/// Binds `127.0.0.1:port` for `--control` with its token: the one given (64 hex characters),
/// otherwise the one in `agent-control.token` in the settings folder (created when missing), which
/// `gridcraft-cli send` reads.
fn bind_control(port: u16, token: Option<&str>, args: &DesktopArgs) -> Result<LaunchControl, String> {
    use craft_automation::security::server_token;
    let token = match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => server_token(Some(t), None).map_err(|e| format!("the control token: {e}"))?,
        None => {
            let dir = config_dir().ok_or("no settings folder for the control token; set GRIDCRAFT_CONTROL_TOKEN (64 hex characters)")?;
            server_token(None, Some(&dir.join(craft_control::agents::TOKEN_FILE))).map_err(|e| format!("the control token: {e}"))?
        }
    };
    let folders = (args.read_root.is_some() || args.write_root.is_some()).then(|| {
        let mut f = craft_control::agents::AgentFolders::default();
        f.read = args.read_root.as_deref().map(std::path::PathBuf::from);
        f.write = args.write_root.as_deref().map(std::path::PathBuf::from);
        f
    });
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("couldn't listen on 127.0.0.1:{port}: {e}"))?;
    Ok(LaunchControl { listener, token, folders })
}

/// Runs without preferences (`GRIDCRAFT_NO_PREFS`, agents' test runs) neither read nor write
/// them, and keep no log file.
fn prefs_enabled() -> bool {
    std::env::var_os("GRIDCRAFT_NO_PREFS").is_none()
}

/// Where the log files live: `logs` in the settings folder, next to `ui.json` (see `logging`).
fn log_dir() -> Option<std::path::PathBuf> {
    app_dirs::log_dir()
}

/// Load saved interface and engine preferences, canonicalizing unsupported legacy region tags.
fn load_prefs(app: &mut SheetApp) {
    if !prefs_enabled() {
        return;
    }
    // First run (or a ui.json without a usable language): follow the desktop's language.
    app.ui.language = gridcraft_ui_egui::i18n::Language::system();
    // ...and its light or dark appearance (#239), until a theme is chosen and saved in ui.json.
    app.ui.system_theme = true;
    let Some(dir) = config_dir() else { return };
    if let Ok(b) = std::fs::read(dir.join("ui.json"))
        && let Ok(ui) = serde_json::from_slice::<gridcraft_ui_egui::UiState>(&b)
    {
        let saved = serde_json::from_slice(&b).ok().and_then(|v| gridcraft_ui_egui::i18n::saved_language(&v));
        let language = saved.unwrap_or(app.ui.language);
        app.ui = ui.at_startup();
        app.ui.language = language;
    }
    if let Ok(b) = std::fs::read(dir.join("prefs.json"))
        && let Ok(p) = serde_json::from_slice::<gridcraft_engine::Prefs>(&b)
    {
        app.session.prefs = p;
        // Older files have no region and inherit `auto`. Keep it as a mode, not the current OS tag.
        if app.session.prefs.region != "auto" && gridcraft_engine::find_region(&app.session.prefs.region).is_err() {
            app.session.prefs.region = "auto".into();
        }
    }
}

/// The longest user name kept, in characters — the same cap PR #3550's `options.userName` puts on
/// a name typed into File › Options. It is why a cap is needed at all: the name goes into the
/// workbook properties and next to every note, comment and revision, and the system's GECOS field
/// is free text someone may have filled with anything; an unbounded one would sit in the file and
/// in every comment box forever. Only the kept characters are copied, however long `name` is.
const MAX_USER_NAME_CHARS: usize = 200;

/// A user name as the preferences keep it, before it is saved: control characters (tabs, line
/// breaks) become spaces, the ends are trimmed and at most [`MAX_USER_NAME_CHARS`] characters are
/// kept; `None` when nothing but spaces is left. This is the shape PR #3550's `clean_user_name`
/// will give a name typed into File › Options; the engine gets its own with that command, and
/// until it lands the system's name is cleaned here so both ways keep a name the same.
fn clean_user_name(name: &str) -> Option<String> {
    let name = name.trim_matches(|c: char| c.is_whitespace() || c.is_control());
    let kept: String = name.chars().take(MAX_USER_NAME_CHARS).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let kept = kept.trim_end();
    (!kept.is_empty()).then(|| kept.to_string())
}

/// The system account's name ([`user_name`], #1449) while the user name is still unset: on the
/// first start, or with preferences saved before there was a name to keep (they hold
/// [`DEFAULT_USER_NAME`]). A name kept with the preferences always wins, and the system is asked
/// only until one is saved: `save_prefs` writes the name from then on. A name of only spaces
/// counts as unset (File › Options will not keep one), but an empty name is the person's own
/// choice to sign with nothing, and stays. The name goes through [`clean_user_name`], as one
/// typed in Options will be. A run without preferences never asks the system, so what it saves or
/// shows stays the same on every machine; that decision arrives as `prefs_on` (the caller's
/// [`prefs_enabled`]) rather than being read from the environment here, so the tests cover both
/// kinds of run.
fn use_system_user_name(app: &mut SheetApp, prefs_on: bool, system: impl FnOnce() -> Option<String>) {
    let kept = &app.session.prefs.user_name;
    let unset = kept == DEFAULT_USER_NAME || (!kept.is_empty() && kept.trim().is_empty());
    if !prefs_on || !unset {
        return;
    }
    if let Some(name) = system().as_deref().and_then(clean_user_name) {
        // The name itself stays out of the log: `gridcraft.log` is kept and rotated on the machine
        // of whoever runs it, and would carry a personal name long after the preference changed.
        log::debug!("user name: this start takes the account's name");
        app.session.prefs.user_name = name;
    }
}

/// Persist interface preferences and deliberate engine choices; session-only overrides are excluded.
fn save_prefs(app: &SheetApp) {
    if !prefs_enabled() {
        return;
    }
    let Some(dir) = config_dir() else { return };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        log::warn!("could not create the settings folder {}: {error}", dir.display());
        return;
    }
    for (name, bytes) in [("ui.json", serde_json::to_vec_pretty(&app.ui)), ("prefs.json", serde_json::to_vec_pretty(&app.session.prefs))] {
        match bytes {
            Ok(bytes) => {
                if let Err(error) = std::fs::write(dir.join(name), bytes) {
                    log::warn!("could not save {name}: {error}");
                }
            }
            Err(error) => log::warn!("could not serialize {name}: {error}"),
        }
    }
}

/// Read the system clipboard through the shared handle, creating it on first use.
fn read_clipboard<T>(
    handle: &RefCell<Option<arboard::Clipboard>>,
    read: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
) -> Option<T> {
    let mut clipboard = handle.try_borrow_mut().ok()?;
    if clipboard.is_none() {
        *clipboard = arboard::Clipboard::new().ok();
    }
    read(clipboard.as_mut()?).ok()
}

fn services() -> Services {
    // Keep the owner alive: X11/Wayland serve clipboard data from this handle.
    let clipboard: Rc<RefCell<Option<arboard::Clipboard>>> = Rc::default();
    let (html_clipboard, text_clipboard, image_clipboard) = (clipboard.clone(), clipboard.clone(), clipboard.clone());
    Services {
        copy_html: Some(Box::new(move |html, text| {
            let mut clipboard = clipboard.borrow_mut();
            if clipboard.is_none() {
                *clipboard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
            }
            clipboard.as_mut().ok_or("clipboard unavailable")?.set_html(html, Some(text)).map_err(|e| e.to_string())
        })),
        paste_html: Some(Box::new(move || read_clipboard(&html_clipboard, |clipboard| clipboard.get().html()))),
        paste_text: Some(Box::new(move || read_clipboard(&text_clipboard, |clipboard| clipboard.get_text()))),
        paste_image: Some(Box::new(move || {
            let image = read_clipboard(&image_clipboard, |clipboard| clipboard.get_image())?;
            image::RgbaImage::from_raw(u32::try_from(image.width).ok()?, u32::try_from(image.height).ok()?, image.bytes.into_owned())
        })),
        pick_open: Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Spreadsheets", &["xlsx", "xlsm", "xls", "xlsb", "ods", "csv", "tsv", "txt", "slk", "json"])
                .add_filter("Excel Workbook", &["xlsx", "xlsm"])
                .add_filter("Excel 97-2003 Workbook (import)", &["xls"])
                .add_filter("Excel Binary Workbook (data import)", &["xlsb"])
                .add_filter("OpenDocument Spreadsheet (data import)", &["ods"])
                .add_filter("CSV", &["csv"])
                .pick_file()
                .and_then(|p| p.to_str().map(str::to_string))
        })),
        pick_text: Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Text files", &["csv", "tsv", "txt", "json"])
                .add_filter("CSV", &["csv"])
                .pick_file()
                .and_then(|p| p.to_str().map(str::to_string))
        })),
        pick_picture: Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Pictures (PNG, JPEG)", &["png", "jpg", "jpeg"])
                .pick_file()
                .and_then(|p| p.to_str().map(str::to_string))
        })),
        pick_save: Some(Box::new(|suggested: &str| {
            let path = std::path::Path::new(suggested);
            let stem = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Book1").to_string();
            // The suggested name's type (an export asks for .pdf, .csv or .html) comes first.
            const TYPES: [(&str, &str); 5] = [
                ("Excel Workbook (.xlsx)", "xlsx"),
                ("CSV UTF-8 (.csv)", "csv"),
                ("Web Page (.html)", "html"),
                ("PDF (.pdf)", "pdf"),
                ("GridCraft Workbook (.json)", "json"),
            ];
            let ext = path.extension().and_then(std::ffi::OsStr::to_str).map(str::to_ascii_lowercase).filter(|e| TYPES.iter().any(|(_, x)| x == e));
            let ext = ext.unwrap_or_else(|| "xlsx".to_string());
            let mut dialog = rfd::FileDialog::new().set_file_name(format!("{stem}.{ext}"));
            for (label, x) in TYPES.iter().filter(|(_, x)| *x == ext).chain(TYPES.iter().filter(|(_, x)| *x != ext)) {
                dialog = dialog.add_filter(*label, &[*x]);
            }
            dialog.save_file().and_then(|p| p.to_str().map(str::to_string))
        })),
        open_url: Some(Box::new(|url: &str| open_with_system(url))),
        printers: Some(print::discover()),
        print_native: Some(print::submit()),
        ..Default::default()
    }
}

/// Opens a URL or file with the system's default application.
fn open_with_system(target: &str) {
    // Last line of defence behind `link.open` and the click prompt: the system only ever gets
    // http, https and mailto addresses.
    let gridcraft_engine::links::LinkKind::External(target) = gridcraft_engine::links::classify(target) else {
        log::warn!("refused to open {target:?}: only http, https and mailto links are opened");
        return;
    };
    // By absolute path where the platform has one (#2176): a bare `explorer` would be looked up
    // in the application's directory first.
    let env = |key: &str| std::env::var(key).ok();
    let (system_root, windir) = (env("SystemRoot"), env("windir"));
    let Some((program, arg)) = opener::opener_command(opener::Os::current(), &target, system_root.as_deref(), windir.as_deref()) else {
        log::warn!("refused to open {target:?}: it could be read as an option");
        return;
    };
    if let Err(e) = std::process::Command::new(&program).arg(&arg).spawn() {
        log::warn!("{} {arg}: {e}", program.display());
    }
}

fn icon() -> Option<egui::IconData> {
    #[cfg(target_os = "macos")]
    let bytes = include_bytes!("../../../assets/app-icon/gridcraft-macos-512.png");
    #[cfg(not(target_os = "macos"))]
    let bytes = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/ai.storyteller.gridcraft.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

fn initialize_nightly_process_identity() -> Result<(), process_identity::IdentityError> {
    process_identity::initialize(
        build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1,
        gridcraft_ui_egui::channel::id_for(gridcraft_ui_egui::channel::Channel::NightlyV1),
    )
}

/// Whether a refusal may also open a native message box. Standard error always carries the reason;
/// this only adds a box where one renders without the app's event loop. Never on macOS: rfd's alert
/// there needs the AppKit run loop this start has not reached, so a refused nightly launch hung in
/// an invisible modal instead of exiting (GridCraft Mac smoke, 2026-11-26).
fn refusal_dialog(flavor: build_flavor::BuildFlavor, desktop_session: bool, macos: bool) -> bool {
    build_flavor::needs_native_error(flavor, desktop_session) && !macos
}

/// Tell a desktop user why a nightly launch was refused, in a native box where one renders without the
/// app's event loop (Windows, X11/Wayland), and on standard error always. A headless form (`--version`
/// on a runner) never gets here: the version query is answered before this and before any profile work.
fn report_launch_profile_error(error: &str) {
    eprintln!("GridCraft launch profile: {error}");
    let desktop_session = cfg!(windows)
        || cfg!(target_os = "macos")
        || (cfg!(target_os = "linux") && ["DISPLAY", "WAYLAND_DISPLAY"].into_iter().any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty())));
    if refusal_dialog(build_flavor::COMPILED, desktop_session, cfg!(target_os = "macos")) {
        if let Err(error) = initialize_nightly_process_identity() {
            eprintln!("GridCraft launch profile: {error}");
            return;
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let _ = rfd::MessageDialog::new()
            .set_title("GridCraft Nightly")
            .set_description(error)
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
    }
}

/// Select the immutable launch channel and profile before any startup service or side effect.
/// `None` means the answer was printed (`--version`) and the process is done.
fn prepare_launch() -> Option<Vec<std::ffi::OsString>> {
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let nightly_build = build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1;
    // Plain `--version` / `-V` on a nightly build is answered before any profile resolution,
    // process identity, IPC, or window (a dialog here would hang a headless runner and fail a
    // Linux build, and `--version` must still work when HOME / LOCALAPPDATA is unset).
    if nightly_build && build_flavor::version_query(&argv) {
        use std::io::Write as _;
        let version = build_flavor::version(build_flavor::COMPILED, env!("GRIDCRAFT_BUILT_VERSION"));
        let _ = writeln!(std::io::stdout(), "{} {version}", gridcraft_ui_egui::channel::name_for(gridcraft_ui_egui::channel::Channel::Stable));
        return None;
    }
    let spec = profile_root::app_spec();
    let launch = craft_nightly::prepare_launch(build_flavor::COMPILED, &spec, argv.iter().cloned(), &craft_nightly::StartupOptions::default())
        .unwrap_or_else(|error| {
            report_launch_profile_error(&error.to_string());
            std::process::exit(2)
        });
    // Launcher's `--launch-profile nightly-v1 --profile-root <dir> [--] --version`:
    // `craft_nightly::prepare_launch` performs no filesystem preparation and installs no profile.
    if nightly_build && launch.is_version_query() {
        use std::io::Write as _;
        let version = build_flavor::version(build_flavor::COMPILED, env!("GRIDCRAFT_BUILT_VERSION"));
        let _ = writeln!(std::io::stdout(), "{} {version}", gridcraft_ui_egui::channel::name_for(gridcraft_ui_egui::channel::Channel::Stable));
        return None;
    }
    if let Err(error) = initialize_nightly_process_identity() {
        report_launch_profile_error(&error.to_string());
        std::process::exit(2);
    }
    let channel =
        if launch.profile.is_nightly() { gridcraft_ui_egui::channel::Channel::NightlyV1 } else { gridcraft_ui_egui::channel::Channel::Stable };
    if let Err(error) = gridcraft_ui_egui::channel::select(channel, env!("GRIDCRAFT_BUILT_VERSION")) {
        report_launch_profile_error(&error);
        std::process::exit(2);
    }
    Some(launch_profile::restore_launcher_separator(&argv, launch.passthrough_args))
}

/// The app's own command line, once the launch profile's tokens are gone: `--control`,
/// `--control-token`, `--sample` and the files to open. `--` ends the options, and everything after
/// it is a file, even a name that reads like one — that is how the Launcher hands a nightly its
/// documents (`launch_profile::restore_launcher_separator` preserves the separator first), so the
/// separator itself is never opened as a file.
#[derive(Default, PartialEq)]
struct DesktopArgs {
    control_port: Option<u16>,
    control_token: Option<String>,
    /// `--automation-read-root` / `--automation-write-root`: the folders `--control` requests may
    /// use instead of the agent folders.
    read_root: Option<String>,
    write_root: Option<String>,
    /// An option given without its value (`--automation-write-root` last, or followed by another
    /// option): the launch is refused rather than run with other folders.
    invalid: Option<String>,
    sample: Option<String>,
    region: Option<&'static gridcraft_engine::core::Region>,
    files: Vec<String>,
}

impl std::fmt::Debug for DesktopArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Destructured without `..`, so a field added later does not compile until it is decided
        // here whether it may appear in diagnostics.
        let Self { control_port, control_token, read_root, write_root, invalid, sample, region, files } = self;
        f.debug_struct("DesktopArgs")
            .field("control_port", control_port)
            .field("control_token", &control_token.as_ref().map(|_| "<redacted>"))
            .field("read_root", read_root)
            .field("write_root", write_root)
            .field("invalid", invalid)
            .field("sample", sample)
            .field("region", &region.map(|r| r.tag))
            .field("files", files)
            .finish()
    }
}

/// The app uses the host's numeric conventions, not the translated interface language.
/// `os_marks`: Windows and macOS report the user's own decimal and grouping marks. Elsewhere the
/// only such overrides come from the C locale, which states no regional preference.
fn grid_region(settings: &craft_i18n::Region, os_marks: bool) -> gridcraft_engine::core::Region {
    use gridcraft_engine::core::region;
    let base = region::lookup(&settings.numbers);
    let (os_decimal, os_grouping) = if os_marks { (settings.decimal, settings.grouping) } else { (None, None) };
    // GridCraft's own table is authoritative for its regions (fr-CH writes 1'234.5 where CLDR has a
    // decimal comma). CLDR, as the other Craft apps use it, covers locales the table lacks.
    if os_decimal.is_none() && os_grouping.is_none() && region::find(&settings.numbers).is_some() {
        return *base;
    }
    let defaults = craft_i18n::Region::from_tag(&settings.numbers);
    let format = craft_i18n::Format::new(&defaults, craft_i18n::Digits::Latin);
    let decimal_text = format.number_ungrouped(1.5, 1);
    let group_text = format.number(1_234_567.5, 1);
    let decimal = os_decimal.or_else(|| decimal_text.strip_prefix('1')?.strip_suffix('5')?.chars().next()).unwrap_or(base.decimal);
    // Read marks off the formatted digits: the shared convenience `separators` omits whitespace,
    // including the nonbreaking space that is a real grouping separator in France.
    let group = os_grouping.unwrap_or_else(|| {
        group_text
            .split_once(decimal_text.chars().find(|c| !c.is_ascii_digit()).unwrap_or(base.decimal))
            .and_then(|(whole, _)| whole.chars().find(|c| !c.is_ascii_digit()))
    });
    base.with_number_symbols(decimal, group)
}

fn system_grid_region() -> &'static gridcraft_engine::core::Region {
    static REGION: std::sync::OnceLock<gridcraft_engine::core::Region> = std::sync::OnceLock::new();
    REGION.get_or_init(|| grid_region(&craft_i18n::Region::system(), cfg!(any(windows, target_vendor = "apple"))))
}

fn desktop_args(args: &[String], control_port: Option<u16>, control_token: Option<String>) -> DesktopArgs {
    let mut parsed = DesktopArgs { control_port, control_token, ..DesktopArgs::default() };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                parsed.files.extend(args[i + 1..].iter().cloned());
                break;
            }
            "--control" => {
                i += 1;
                parsed.control_port = args.get(i).and_then(|p| p.parse().ok());
            }
            "--control-token" => {
                i += 1;
                parsed.control_token = args.get(i).cloned();
            }
            flag @ ("--automation-read-root" | "--automation-write-root") => {
                i += 1;
                match args.get(i).filter(|v| !v.is_empty() && !v.starts_with("--")) {
                    Some(dir) if flag == "--automation-read-root" => parsed.read_root = Some(dir.clone()),
                    Some(dir) => parsed.write_root = Some(dir.clone()),
                    None => {
                        parsed.invalid.get_or_insert_with(|| format!("{flag} needs a folder"));
                        // The option in the value position is read as an option again.
                        i -= 1;
                    }
                }
            }
            "--sample" => {
                i += 1;
                parsed.sample = Some(args.get(i).cloned().unwrap_or_else(|| "sales".into()));
            }
            flag if flag == "--region" || flag.starts_with("--region=") => {
                let value = flag.strip_prefix("--region=").or_else(|| {
                    i += 1;
                    args.get(i).map(String::as_str)
                });
                let result = value
                    .ok_or_else(|| "--region needs a tag such as en-GB or it-IT".to_owned())
                    .and_then(|tag| gridcraft_engine::find_region(tag).map_err(|e| format!("--region: {e}")));
                match result {
                    Ok(region) => parsed.region = Some(region),
                    Err(error) => {
                        parsed.invalid.get_or_insert(error);
                    }
                }
            }
            a if a.starts_with("-psn_") => {}
            a => parsed.files.push(a.to_string()),
        }
        i += 1;
    }
    parsed
}

/// A nightly owns no control channel, and only options count: everything after `--` is a file, so a
/// document named `--control` is opened rather than read as a flag.
fn nightly_control_refused(nightly: bool, args: &[String]) -> bool {
    let options_end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    nightly
        && args[..options_end]
            .iter()
            .any(|a| matches!(a.as_str(), "--control" | "--control-token" | "--automation-read-root" | "--automation-write-root"))
}

fn main() -> eframe::Result<()> {
    // A confined launcher run (`gridcraft_sandbox::launch_command`, which a Python cell starts from
    // this same executable) comes before everything else: it opens no window, writes no log, and
    // becomes the program it confines. It must stay ahead of the launch profile, or a nightly build
    // would refuse its own sandbox helper.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = gridcraft_sandbox::handle_args(&raw) {
        std::process::exit(code);
    }
    // Then the Launcher protocol and the version query (see `prepare_launch`).
    let Some(arguments) = prepare_launch() else { return Ok(()) };
    // A nightly profile owns its control tokens as well, so even a nightly build that is asked
    // for a control server can never write the stable app's token file.
    if let Some(root) = launch_profile::current().root() {
        // The nightly channel has no control server; its profile's control folder must still be
        // its own, as the profile's other folders are.
        match profile_root::control_directory(root) {
            Ok(_) => {}
            Err(error) => {
                report_launch_profile_error(&error);
                std::process::exit(2);
            }
        }
    }
    // First, so the panic hook and every start-up warning are recorded (`logging`).
    let logger = logging::install();
    // Commands catch their panics (`Session::execute`), but the default hook only prints to
    // standard error; this one sends every panic, caught or not, to the log file too, with a
    // backtrace when RUST_BACKTRACE is set.
    std::panic::set_hook(Box::new(|info| {
        let trace = std::backtrace::Backtrace::capture();
        let report = if trace.status() == std::backtrace::BacktraceStatus::Captured {
            format!("internal error: {info}\n{trace}")
        } else {
            format!("internal error: {info}")
        };
        // Standard error and the log file; standard error alone when RUST_LOG turned errors off.
        if log::log_enabled!(log::Level::Error) {
            log::error!("{report}");
        } else {
            // `eprintln!` panics on a broken stderr pipe, and a panic inside the panic hook aborts.
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("gridcraft: {report}\n"));
        }
    }));
    let args: Vec<String> = arguments.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let nightly = gridcraft_ui_egui::channel::current() == gridcraft_ui_egui::channel::Channel::NightlyV1;
    // The restart helper a self-update spawns: it finishes the swap and relaunches, then exits.
    // A nightly has no updater, so it never runs this and never inherits a stable swap.
    if !nightly
        && let Some(done) = craft_update::self_update::finish(&gridcraft_ui_egui::UPDATE_APP, &std::env::args_os().skip(1).collect::<Vec<_>>())
    {
        if let Err(e) = done {
            eprintln!("GridCraft update helper failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // Before `--` only: everything after it is a file, even one named `--version`.
    if arguments.iter().take_while(|a| *a != "--").any(|a| a == "--version" || a == "-V") {
        println!("GridCraft {}", gridcraft_ui_egui::channel::version());
        return Ok(());
    }
    // The control channel is a stable-only service: a nightly window owns no port, writes no
    // token and never inherits the stable app's `GRIDCRAFT_CONTROL_PORT`/`GRIDCRAFT_CONTROL_TOKEN`.
    if nightly_control_refused(nightly, &args) {
        eprintln!("GridCraft Nightly: the control channel is not part of the nightly channel");
        std::process::exit(2);
    }
    let control_port: Option<u16> = (!nightly).then(|| std::env::var("GRIDCRAFT_CONTROL_PORT").ok().and_then(|p| p.parse().ok())).flatten();
    let control_token: Option<String> = (!nightly).then(|| std::env::var("GRIDCRAFT_CONTROL_TOKEN").ok()).flatten();
    let parsed = desktop_args(&args, control_port, control_token);
    let (control_port, control_token, sample, files) =
        (parsed.control_port, parsed.control_token.clone(), parsed.sample.clone(), parsed.files.clone());
    if let Some(problem) = &parsed.invalid {
        eprintln!("gridcraft: {problem}");
        std::process::exit(2);
    }
    // `--control`: bound now, so a taken port or a bad token fails before a window opens.
    let control = match control_port.map(|port| bind_control(port, control_token.as_deref(), &parsed)).transpose() {
        Ok(control) => std::cell::Cell::new(control),
        Err(e) => {
            eprintln!("gridcraft: --control: {e}");
            std::process::exit(2);
        }
    };
    // The log file lives in the settings folder, next to the preferences; opened after the
    // arguments, so `--version` leaves no file behind. Records logged until now are written to it
    // first. Runs without preferences (agents' test runs) log to standard error only, so they
    // don't rotate away the user's own logs.
    if let Some(logger) = logger {
        match log_dir().filter(|_| prefs_enabled()) {
            Some(dir) => match logger.attach_dir(&dir) {
                Ok(path) => {
                    log::info!("{} {}, log file {}", gridcraft_ui_egui::channel::name(), gridcraft_ui_egui::channel::version(), path.display())
                }
                // Standard error only by now (`attach_dir` gave up on the file); unlike `eprintln!`, never panics.
                Err(e) => log::warn!("no log file: {e}"),
            },
            None => logger.no_file(),
        }
    }
    let mut app = SheetApp::new(Session::new(), services());
    app.watch_desktop_theme();
    // Load the saved region and then the explicit override before a sample, blank workbook
    // or command-line file can perform its first recalculation.
    load_prefs(&mut app);
    if prefs_enabled() {
        app.session.set_system_region(system_grid_region());
    }
    if let Some(region) = parsed.region {
        app.session.set_region_override(region);
    }
    if let Some(s) = &sample
        && let Err(e) = app.session.execute("file.new", json!({"sample": s}))
    {
        log::warn!("sample {s}: {e}");
    }
    use_system_user_name(&mut app, prefs_enabled(), user_name::system);
    // Stamp the startup workbook's author from the persisted user name.
    if app.session.documents().is_empty() {
        app.session.new_workbook();
    }
    app.after_engine(); // Show warnings from the sample.
    // Nightly installations are updated by the Launcher.
    if !nightly {
        app.start_update_check();
    }
    // Nightly session health: the record is written before the window exists and finished by
    // `on_exit`. A record left by an interrupted run is reported once, then cleared on the next
    // clean quit.
    let session_watch = std::sync::Arc::new(std::sync::Mutex::new(None));
    let mut nightly_notice_shown = false;
    match nightly_session::Session::begin_with_health(launch_profile::current().root(), env!("GRIDCRAFT_BUILT_VERSION")) {
        Ok((watch, unavailable)) => {
            if let Some(watch) = &watch
                && watch.previous_unclean()
            {
                app.notice = Some(gridcraft_ui_egui::Notice {
                    text: "The last GridCraft Nightly session did not finish cleanly. Your saved workbooks are as you left them; only unsaved changes are affected.".into(),
                    kind: gridcraft_ui_egui::NoticeKind::Warning,
                    action: None,
                });
                nightly_notice_shown = true;
            }
            if unavailable {
                log::warn!("this window shares a GridCraft Nightly profile another window owns; its exit is not recorded");
            }
            *session_watch.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = watch;
        }
        Err(error) => log::warn!("Nightly session state was not written: {error}"),
    }
    // Files named on the command line (a double-click on Windows and Linux) open as File › Open
    // opens them: a password-protected one asks for its password, and errors are shown, not
    // only logged. Each replaces the untouched blank Book1, as a file opened from Finder does.
    for f in &files {
        app.open_path(f);
    }
    // Linux/BSD: Excel's layout — no window-manager title bar above ours; our title bar carries the
    // window controls. `GRIDCRAFT_SYSTEM_TITLEBAR=1` keeps the system frame.
    app.window_controls = cfg!(not(any(target_os = "macos", target_os = "windows"))) && std::env::var_os("GRIDCRAFT_SYSTEM_TITLEBAR").is_none();
    // The window carries its channel's name and OS app id: a nightly window is never mistaken for
    // the stable one by a dock, a window manager rule or the taskbar (Windows AUMID above). A
    // Flatpak package carries its own id instead, which is what its .desktop file and portal name.
    let window_app_id =
        std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty()).unwrap_or_else(|| gridcraft_ui_egui::channel::app_id().to_string());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(gridcraft_ui_egui::channel::default_title())
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([640.0, 420.0])
        .with_app_id(window_app_id)
        .with_drag_and_drop(true)
        .with_decorations(!app.window_controls);
    if cfg!(target_os = "macos") {
        viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    }
    if let Some(i) = icon() {
        viewport = viewport.with_icon(i);
    }
    let window_builder = viewport.clone();
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    let mut options = options;
    // Intel Macs: Metal's compiler aborts on wgpu's indirect-validation shaders (see graphics.rs).
    #[cfg(target_os = "macos")]
    graphics::configure_indirect_validation(&mut options, graphics::skips_indirect_validation(true, cfg!(target_arch = "x86_64")));
    // Before eframe creates the wgpu instance: Windows starts on DirectX 12, or OpenGL when
    // DirectX 12 has no GPU driver, and never touches Vulkan unless asked (see graphics.rs).
    #[cfg(target_os = "windows")]
    let backend_override = eframe::wgpu::Backends::from_env();
    #[cfg(target_os = "windows")]
    let (options, first_backends) = {
        let mut options = options;
        let backends = graphics::configure(&mut options, backend_override);
        (options, backends)
    };
    #[cfg(target_os = "windows")]
    let retry_options = options.clone();
    // Registered before the event loop starts, so it catches the Finder event that launched us as
    // well as later ones. Lives until the event loop returns; the app creator only borrows it.
    #[cfg(target_os = "macos")]
    let apple_events = apple_events::AppleEvents::install();
    #[cfg(target_os = "macos")]
    let apple_events = &apple_events;
    // The app waits here until a start gets as far as creating it; a start that fails before
    // (no graphics adapter, device or surface) leaves it here for the next attempt.
    let pending = std::cell::Cell::new(Some(app));
    let run = |options: eframe::NativeOptions| {
        eframe::run_native(
            gridcraft_ui_egui::channel::name(),
            options,
            Box::new(|cc| {
                let Some(mut app) = pending.take() else {
                    return Err("the app was already created".into());
                };
                gridcraft_ui_egui::framework::install(&cc.egui_ctx)?;
                SheetApp::setup_context_for_language(&cc.egui_ctx, app.ui.dark, app.ui.language);
                if let Some(control) = control.take() {
                    let host = craft_ui::runtime::windows::WindowHost::of(&cc.egui_ctx);
                    let (requests, server) = craft_automation::server::serve(control.listener, control.token, host)?;
                    eprintln!("gridcraft: control server listening on {}", server.addr);
                    app.agents = Some(agents_for(&cc.egui_ctx, prefs_enabled()).launched_with_control(server, requests, control.folders));
                } else if !nightly && prefs_enabled() && config_dir().is_some() {
                    app.agents = Some(agents_for(&cc.egui_ctx, true));
                }
                let windows = DocWindows::new(&mut app, window_builder.clone(), DocWindows::platform_quits_with_last_window());
                Ok(Box::new(App {
                    app,
                    windows,
                    #[cfg(target_os = "macos")]
                    menu: None,
                    #[cfg(target_os = "macos")]
                    apple_events: apple_events.connect(&cc.egui_ctx),
                    nightly: session_watch.clone(),
                    nightly_notice_shown,
                }))
            }),
        )
    };
    let result = run(options);
    // A graphics error before the app existed: start once more with the other backend (eframe
    // reuses its event loop for the second run). Errors after that, or from winit, are returned.
    #[cfg(target_os = "windows")]
    let result = if let Err(eframe::Error::Wgpu(e)) = &result
        && let Some(app) = pending.take()
        && let Some(backends) = graphics::fallback_backends(backend_override, first_backends)
    {
        log::error!("graphics: the renderer didn't start on {first_backends:?} ({e}); trying {backends:?}");
        pending.set(Some(app));
        let mut options = retry_options;
        graphics::configure_backends(&mut options, backends);
        run(options)
    } else {
        result
    };
    // A start that failed before the app existed never reached `on_exit`, and on the platforms
    // where the event loop returns this is also the end of a clean exit. `finish_once` makes the
    // second of the two calls a no-op, so a successor's record is never touched.
    nightly_session::finish_once(&session_watch, nightly_notice_shown);
    // Say why instead of exiting silently (`start_failure`).
    if let Err(e) = &result {
        start_failure::report(e);
    }
    result
}

#[cfg(test)]
mod region_tests {
    use super::{desktop_args, grid_region};

    /// Build owned startup arguments for synthetic parser tests.
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn system_region_preserves_a_custom_separator_pair_and_disabled_grouping() {
        use gridcraft_engine::core::{Value, date::DateSystem, parse::parse_input_in, region::Grouping};
        let mut os = craft_i18n::Region::from_tag("en-US");
        os.decimal = Some(',');
        os.grouping = Some(Some('\u{202f}'));
        let region = grid_region(&os, true);
        assert_eq!((region.tag, region.decimal, region.group), ("en-US", ',', '\u{202f}'));
        assert_eq!(parse_input_in("1\u{202f}234,50", DateSystem::D1900, &region).value, Value::Number(1234.5));
        os.grouping = Some(Some(','));
        let region = grid_region(&os, true);
        assert_eq!(region.grouping, Grouping::None);
        assert_eq!(parse_input_in("1,234", DateSystem::D1900, &region).value, Value::Number(1.234));
    }

    #[test]
    fn locale_only_hosts_keep_the_table_and_treat_c_as_no_preference() {
        use gridcraft_engine::core::region::Grouping;
        // LC_NUMERIC=C states no preference: thousands stay grouped.
        let c = grid_region(&craft_i18n::Region::from_tag("C"), false);
        assert_eq!((c.decimal, c.group, c.grouping), ('.', ',', Grouping::Thousands));
        // GridCraft's table writes Swiss French 1'234.5, as glibc does.
        let ch = grid_region(&craft_i18n::Region::from_tag("fr-CH"), false);
        assert_eq!((ch.decimal, ch.group), ('.', '\''));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_numeric_locale_survives_into_grid_formatting() {
        // Run the same test in a clean process: never change the parent test runner's locale.
        const CHILD: &str = "GRIDCRAFT_TEST_NUMERIC_LOCALE";
        if std::env::var_os(CHILD).is_some() {
            let region = super::system_grid_region();
            assert_eq!(region.decimal, ',');
            assert!(region.is_group('\u{202f}'));
        } else {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "region_tests::linux_numeric_locale_survives_into_grid_formatting"])
                .env(CHILD, "1")
                .env_remove("LC_ALL")
                .env("LC_NUMERIC", "fr_FR.UTF-8")
                .env("LANG", "en_US.UTF-8")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            // A renamed test would run nothing and still exit 0.
            assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}");
        }
    }

    #[test]
    fn region_override_preserves_other_startup_arguments() {
        let parsed = desktop_args(
            &args(&["--control", "7979", "--control-token", "fixture", "--region", "it-IT", "--sample", "sales", "book.xlsx"]),
            None,
            None,
        );
        assert_eq!(parsed.control_port, Some(7979));
        assert_eq!(parsed.control_token.as_deref(), Some("fixture"));
        assert_eq!(parsed.sample.as_deref(), Some("sales"));
        assert_eq!(parsed.files, ["book.xlsx"]);
        assert_eq!(parsed.region.map(|r| r.tag), Some("it-IT"));
        assert!(parsed.invalid.is_none());
        assert!(desktop_args(&args(&["book.xlsx"]), None, None).region.is_none());
    }

    #[test]
    fn region_override_stops_at_file_delimiter() {
        let files = ["--region=invalid", "--region", "--control", "book.xlsx"];
        let argv = args(&[&["--"][..], &files].concat());
        let parsed = desktop_args(&argv, None, None);
        assert_eq!(parsed.files, args(&files));
        assert!(parsed.region.is_none() && parsed.invalid.is_none());
    }

    #[test]
    fn region_override_preserves_other_option_values() {
        for option in ["--control", "--control-token", "--sample"] {
            for payload in ["--region=it-IT", "--region"] {
                let parsed = desktop_args(&args(&[option, payload, "--region", "en-GB", "book.xlsx"]), None, None);
                assert_eq!(parsed.region.map(|r| r.tag), Some("en-GB"));
                assert_eq!(parsed.files, ["book.xlsx"]);
                assert!(parsed.invalid.is_none());
            }
        }
        let parsed = desktop_args(&args(&["--automation-read-root", "--region", "en-GB", "book.xlsx"]), None, None);
        assert!(parsed.invalid.is_some(), "a missing folder is not repaired by consuming the region flag");
    }

    #[test]
    fn region_override_accepts_both_forms_and_canonicalizes_tags() {
        for (argv, tag) in [(&["--region=en_gb"][..], "en-GB"), (&["--region", "IT_it"][..], "it-IT"), (&["--region=ja-JP"][..], "ja-JP")] {
            let parsed = desktop_args(&args(argv), None, None);
            assert_eq!(parsed.region.map(|r| r.tag), Some(tag));
            assert!(parsed.invalid.is_none());
        }
    }

    #[test]
    fn native_region_override_does_not_persist_across_launches() {
        for saved in ["en-US", "en-GB"] {
            let mut s = gridcraft_engine::Session::new();
            s.prefs = serde_json::from_value(serde_json::json!({"numberRegion": saved})).unwrap();
            let region = desktop_args(&args(&["--region=it_IT"]), None, None).region;
            s.set_region_override(region.unwrap());
            s.new_workbook();
            s.execute("cell.set", serde_json::json!({"cell":"A1", "input":"=DATEVALUE(\"13/01/2026\")"})).unwrap();
            assert_eq!(s.region().tag, "it-IT");
            assert_eq!(s.doc().unwrap().wb.region.tag, "it-IT");
            assert_eq!(
                s.doc().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::new(0, 0)),
                gridcraft_engine::core::Value::Number(46035.0)
            );
            let bytes = serde_json::to_vec(&s.prefs).unwrap();
            let mut restarted = gridcraft_engine::Session::new();
            restarted.prefs = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(restarted.region().tag, saved);
        }
    }

    /// Explicit app.region choices replace the transient override, even when selecting its current tag.
    #[test]
    fn native_region_override_preserves_deliberate_preference_changes() {
        for chosen in ["it-IT", "ja-JP", "en-US"] {
            let mut s = gridcraft_engine::Session::new();
            let region = desktop_args(&args(&["--region", "it-IT"]), None, None).region;
            s.set_region_override(region.unwrap());
            assert!(s.execute("app.region", serde_json::json!({"region":"unsupported"})).is_err());
            assert_eq!(s.region().tag, "it-IT");
            assert_eq!(s.prefs.region, "auto");
            s.execute("app.region", serde_json::json!({"region": chosen})).unwrap();
            s.new_workbook();
            assert_eq!(s.region().tag, chosen);
            assert_eq!(s.doc().unwrap().wb.region.tag, chosen);
            let mut restarted = gridcraft_engine::Session::new();
            restarted.prefs = serde_json::from_slice(&serde_json::to_vec(&s.prefs).unwrap()).unwrap();
            assert_eq!(restarted.region().tag, chosen);
        }
    }

    #[test]
    /// Reject missing values and unsupported tags before any workbook is opened.
    fn region_override_rejects_missing_and_unsupported_tags() {
        for values in [&["--region"][..], &["--region", "--sample"], &["--region="], &["--region=unknown"], &["--region=42"]] {
            assert!(desktop_args(&args(values), None, None).invalid.is_some(), "{values:?}");
        }
    }
}

#[cfg(test)]
mod packaging_tests {
    use gridcraft_engine::io::FileKind;

    /// The text between `start` and `end` that follows each `marker` in `text`, sorted (e.g. the
    /// `xlsb` in `Classes\.xlsb\OpenWithProgids`).
    fn extensions(text: &str, marker: &str, start: &str, end: char) -> Vec<String> {
        let mut v: Vec<String> = text.split(marker).skip(1).filter_map(|s| s.split_once(start)?.1.split(end).next()).map(str::to_string).collect();
        v.sort();
        v
    }

    /// macOS Open With (`CFBundleDocumentTypes`) offers GridCraft for the same files as Windows
    /// Open with, and GridCraft opens each of them. #321 added `.xlsb` and `.ods` on Windows and
    /// Linux only.
    #[test]
    fn macos_and_windows_offer_the_same_file_types() {
        let plist = include_str!("../../../packaging/macos/Info.plist.in");
        let wxs = include_str!("../../../packaging/windows/gridcraft.wxs");
        let mac = extensions(plist, "<key>CFBundleTypeExtensions</key>", "<string>", '<');
        let win = extensions(wxs, "Key=\"Software\\Classes\\.", "", '\\');
        assert!(mac.iter().any(|e| e == "xlsx"), "Info.plist.in extensions not found: {mac:?}");
        assert_eq!(mac, win);
        for ext in &mac {
            assert!(FileKind::from_path(&format!("book.{ext}")).is_some(), "GridCraft doesn't open .{ext}");
        }
    }
}

#[cfg(test)]
mod launch_separator_tests {
    use super::*;
    use crate::build_flavor::BuildFlavor;

    /// The profile root a Launcher run is started with: absolute for the platform the test runs on.
    /// `craft_nightly::validate_and_prepare_root` refuses a root that is relative there, and a
    /// POSIX path has no drive or UNC prefix, so it is not absolute on Windows - where CI runs
    /// these tests too.
    fn launcher_root() -> &'static str {
        if cfg!(windows) { r"C:\NightlyData\profiles\gridcraft" } else { "/nightly-data/profiles/gridcraft" }
    }

    /// The argv the Launcher starts a nightly with, extended by `tail`, as the start then reads it.
    fn launcher_argv(tail: &[&str]) -> Vec<String> {
        let mut argv: Vec<std::ffi::OsString> =
            ["--launch-profile", "nightly-v1", "--profile-root", launcher_root(), "--"].iter().map(std::ffi::OsString::from).collect();
        argv.extend(tail.iter().map(std::ffi::OsString::from));
        let launch = craft_nightly::parse_startup(
            BuildFlavor::NightlyV1,
            &profile_root::app_spec(),
            argv.iter().cloned(),
            &craft_nightly::StartupOptions::default(),
        )
        .unwrap();
        launch_profile::restore_launcher_separator(&argv, launch.passthrough_args).iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn the_other_platforms_root_spelling_is_refused_as_relative() {
        let foreign = if cfg!(windows) { "/nightly-data/profiles/gridcraft" } else { r"C:\NightlyData\profiles\gridcraft" };
        let result = craft_nightly::validate_and_prepare_root(std::path::Path::new(foreign), &profile_root::app_spec());
        assert!(
            matches!(result, Err(craft_nightly::ProfileError::RelativeProfileRoot(_))),
            "a root that is not absolute on this platform must be refused"
        );
    }

    #[test]
    fn the_launchers_separator_is_never_a_file() {
        let parsed = desktop_args(&launcher_argv(&[]), None, None);
        assert_eq!(parsed, DesktopArgs::default(), "the separator must not reach the file list");
    }

    #[test]
    fn the_control_token_stays_out_of_debug_output() {
        let token = "0123456789abcdef0123456789abcdef";
        let argv = ["--control-token".to_string(), token.to_string()];
        let shown = format!("{:?}", desktop_args(&argv, None, None));
        assert!(!shown.contains(token), "the token must not be printed: {shown}");
        assert!(shown.contains("<redacted>"), "a set token must show as redacted: {shown}");
        let unset = format!("{:?}", desktop_args(&[], None, None));
        assert!(!unset.contains("<redacted>"), "an unset token must not show as redacted: {unset}");
    }

    #[test]
    fn files_after_the_separator_are_opened_in_order() {
        assert_eq!(desktop_args(&launcher_argv(&["a.file"]), None, None).files, ["a.file"]);
        let parsed = desktop_args(&launcher_argv(&["a.file", "--version", "--sample"]), None, None);
        assert_eq!(parsed.files, ["a.file", "--version", "--sample"], "after -- every word is a file");
        assert_eq!((parsed.sample, parsed.control_port), (None, None));
    }

    #[test]
    fn a_control_flag_after_the_separator_is_a_file_not_a_refusal() {
        let argv = launcher_argv(&["--control"]);
        assert!(!nightly_control_refused(true, &argv), "a document named --control must open, not refuse");
        let parsed = desktop_args(&argv, None, None);
        assert_eq!((parsed.control_port, parsed.files), (None, vec!["--control".to_string()]));
    }

    #[test]
    fn an_automation_root_without_its_folder_is_refused() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(desktop_args(&args(&["--control", "7979", "--automation-write-root"]), None, None).invalid.is_some());
        let next_is_an_option = desktop_args(&args(&["--automation-read-root", "--control", "7979"]), None, None);
        assert!(next_is_an_option.invalid.is_some());
        assert_eq!(next_is_an_option.control_port, Some(7979), "the option in the value position still counts");
        let read_only = desktop_args(&args(&["--control", "7979", "--automation-read-root", "in"]), None, None);
        assert_eq!((read_only.read_root.as_deref(), read_only.write_root.as_deref(), read_only.invalid), (Some("in"), None, None));
    }

    #[test]
    fn a_control_flag_before_the_separator_still_names_the_port() {
        let with_file = vec!["--control".to_string(), "7979".to_string(), "--".to_string(), "a.file".to_string()];
        assert!(nightly_control_refused(true, &with_file));
        let parsed = desktop_args(&with_file, None, None);
        assert_eq!((parsed.control_port, parsed.files), (Some(7979), vec!["a.file".to_string()]));
        let plain = vec!["--control".to_string(), "7979".to_string()];
        assert!(nightly_control_refused(true, &plain));
        let parsed = desktop_args(&plain, None, None);
        assert_eq!((parsed.control_port, parsed.files), (Some(7979), Vec::<String>::new()));
        assert!(!nightly_control_refused(false, &plain), "the stable app keeps its control channel");
    }

    #[test]
    fn a_refusal_never_blocks_on_a_modal_before_the_event_loop_on_macos() {
        assert!(refusal_dialog(BuildFlavor::NightlyV1, true, false), "a desktop refusal still shows the box where one renders");
        assert!(!refusal_dialog(BuildFlavor::NightlyV1, true, true), "macOS has no run loop yet: the modal would hang");
        assert!(!refusal_dialog(BuildFlavor::NightlyV1, false, false), "a headless session has no box");
        assert!(!refusal_dialog(BuildFlavor::Stable, true, false), "only a nightly refusal explains itself in a box");
    }
}

#[cfg(test)]
mod user_name_tests {
    use super::*;

    fn app() -> SheetApp {
        SheetApp::new(Session::new(), Services::default())
    }

    #[test]
    fn the_system_user_name_replaces_only_the_default() {
        let mut a = app();
        use_system_user_name(&mut a, true, || Some("  Ann\tLee \n".into()));
        assert_eq!(a.session.prefs.user_name, "Ann Lee", "cleaned as a name typed in Options will be");

        // A chosen name, saved or taken this run, never asks the system again.
        let mut asked = false;
        use_system_user_name(&mut a, true, || {
            asked = true;
            Some("Grace Hopper".into())
        });
        assert!(!asked);
        assert_eq!(a.session.prefs.user_name, "Ann Lee");
        let mut b = app();
        b.session.prefs = serde_json::from_str(r#"{"userName": "Grace Hopper"}"#).unwrap();
        use_system_user_name(&mut b, true, || Some("Ada Lovelace".into()));
        assert_eq!(b.session.prefs.user_name, "Grace Hopper", "a saved name wins");
    }

    #[test]
    fn preferences_holding_the_default_name_take_the_system_one() {
        // Saved before #1449, when every run saved the default; or a name of only spaces, which
        // File › Options never keeps; or a prefs.json without the name at all (serde default).
        for saved in [r#"{"userName": "GridCraft User"}"#, r#"{"userName": "  "}"#, r#"{}"#] {
            let mut a = app();
            a.session.prefs = serde_json::from_str(saved).unwrap();
            use_system_user_name(&mut a, true, || Some("Ada Lovelace".into()));
            assert_eq!(a.session.prefs.user_name, "Ada Lovelace", "{saved}");
        }
    }

    #[test]
    fn a_name_cleared_in_options_stays_cleared() {
        // An empty name in prefs.json is the person's own choice, not a missing name (#1449).
        let mut a = app();
        a.session.prefs = serde_json::from_str(r#"{"userName": ""}"#).unwrap();
        use_system_user_name(&mut a, true, || Some("Ada Lovelace".into()));
        assert_eq!(a.session.prefs.user_name, "", "the cleared name stays cleared");
    }

    #[test]
    fn a_run_without_preferences_never_asks_the_system() {
        // Agents' and test runs (`GRIDCRAFT_NO_PREFS`, which `prefs_enabled` reads) keep the
        // default, so what they save or show stays the same on every machine.
        let mut asked = false;
        let mut a = app();
        use_system_user_name(&mut a, false, || {
            asked = true;
            Some("Ada Lovelace".into())
        });
        assert!(!asked, "no lookup at all");
        assert_eq!(a.session.prefs.user_name, DEFAULT_USER_NAME);
    }

    #[test]
    fn no_usable_system_name_keeps_the_default() {
        for system in [None, Some(String::new()), Some(" \t\n".into()), Some("\u{0}\u{1b}".into())] {
            let mut a = app();
            use_system_user_name(&mut a, true, || system.clone());
            assert_eq!(a.session.prefs.user_name, DEFAULT_USER_NAME, "{system:?}");
        }
    }

    #[test]
    fn a_long_system_name_is_cut_like_a_typed_one_will_be() {
        // Characters, not bytes, as PR #3550's `clean_user_name` counts them.
        let mut a = app();
        use_system_user_name(&mut a, true, || Some("é".repeat(500)));
        let taken = a.session.prefs.user_name;
        assert_eq!(taken.chars().count(), MAX_USER_NAME_CHARS);
        assert_eq!(taken, "é".repeat(MAX_USER_NAME_CHARS));
    }
}
