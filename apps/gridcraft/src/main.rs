//! GridCraft desktop app.
//!
//! Usage: `gridcraft [--control <port> [--control-token <token>] [--automation-read-root <dir>]
//! [--automation-write-root <dir>]] [--sample <name>] [files…]`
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

use std::cell::RefCell;
use std::rc::Rc;

use gridcraft_engine::Session;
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
        && let Ok(p) = serde_json::from_slice(&b)
    {
        app.session.prefs = p;
        if let Some(scripts) = app.session.prefs.scripts_dir.clone() {
            app.session.scripts_dir = Some(scripts);
        }
    }
}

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
        pick_folder: Some(Box::new(|| rfd::FileDialog::new().pick_folder().and_then(|p| p.to_str().map(str::to_string)))),
        pick_script: Some(Box::new(|| {
            rfd::FileDialog::new().add_filter("Office Script (.osts)", &["osts"]).pick_file().and_then(|p| p.to_str().map(str::to_string))
        })),
        pick_bun: Some(Box::new(|| {
            // A Bun download is `bun.exe` on Windows and `bun` (no extension) elsewhere.
            let dialog = rfd::FileDialog::new();
            #[cfg(windows)]
            let dialog = dialog.add_filter("Bun (bun.exe)", &["exe"]);
            dialog.pick_file().and_then(|p| p.to_str().map(str::to_string))
        })),
        pick_picture: Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Pictures (PNG, JPEG)", &["png", "jpg", "jpeg"])
                .pick_file()
                .and_then(|p| p.to_str().map(str::to_string))
        })),
        pick_save: Some(Box::new(|suggested: &str| {
            let (name, offered) = save_choices(suggested);
            let mut dialog = rfd::FileDialog::new().set_file_name(name);
            for (label, x) in offered {
                dialog = dialog.add_filter(label, &[x]);
            }
            dialog.save_file().and_then(|p| p.to_str().map(str::to_string))
        })),
        open_url: Some(Box::new(|url: &str| open_with_system(url))),
        bun_host: Some(Box::new(|| Some(gridcraft_script_bun::script_host()))),
        import_bun: Some(Box::new(|path: &str| install_bun_from(path))),
        printers: Some(print::discover()),
        print_native: Some(print::submit()),
        ..Default::default()
    }
}

/// The Save As name and format filters for a suggested file name. A script export asks for
/// `.osts` and must offer only that: the other formats write a workbook, so one would put the
/// script's text in an `.xlsx`. Every other save offers the workbook formats, the suggested one
/// first, and never `.osts`, which has no workbook writer.
fn save_choices(suggested: &str) -> (String, Vec<(&'static str, &'static str)>) {
    // The suggested name's type (an export asks for .pdf, .csv, .html, .json or .osts) comes first.
    const TYPES: [(&str, &str); 6] = [
        ("Excel Workbook (.xlsx)", "xlsx"),
        ("CSV UTF-8 (.csv)", "csv"),
        ("Web Page (.html)", "html"),
        ("PDF (.pdf)", "pdf"),
        ("GridCraft Workbook (.json)", "json"),
        ("Office Script (.osts)", "osts"),
    ];
    let path = std::path::Path::new(suggested);
    let stem = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Book1").to_string();
    let ext = path.extension().and_then(std::ffi::OsStr::to_str).map(str::to_ascii_lowercase).filter(|e| TYPES.iter().any(|(_, x)| x == e));
    let ext = ext.unwrap_or_else(|| "xlsx".to_string());
    let mut offered: Vec<(&'static str, &'static str)> =
        if ext == "osts" { vec![("Office Script (.osts)", "osts")] } else { TYPES.iter().filter(|(_, x)| *x != "osts").copied().collect() };
    offered.sort_by_key(|(_, x)| *x != ext);
    (format!("{stem}.{ext}"), offered)
}

/// Copies a Bun executable the user downloaded into `<model root>/runtimes/bun`.
fn install_bun_from(path: &str) -> Result<String, String> {
    let source = std::path::Path::new(path);
    if !source.is_file() {
        return Err(format!("{path} is not a file."));
    }
    let target = gridcraft_script_bun::discover::expected_path();
    let dir = target.parent().ok_or_else(|| format!("{} has no folder to go in.", target.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    // Copy into a folder of our own, made fresh for this import: the runtime folder can be a
    // shared install's, where another user could pre-create the staged name as a symlink and a
    // plain copy would write through it.
    let staging = staging_dir(dir)?;
    let staged = staged_path(&staging, &target);
    let placed = stage_and_replace(source, &staged, &target, path);
    let _ = std::fs::remove_dir_all(&staging);
    placed
}

/// Copies `source` to `staged`, makes it executable and checks that it answers as Bun; only then
/// replaces the runtime discovery finds. A wrong or partial copy never becomes the runtime.
fn stage_and_replace(source: &std::path::Path, staged: &std::path::Path, target: &std::path::Path, shown: &str) -> Result<String, String> {
    if let Err(e) = copy_executable(source, staged) {
        let _ = std::fs::remove_file(staged);
        return Err(e);
    }
    // A version string alone proves nothing (a wrapper or another runtime prints one): the staged
    // file must also see Bun's own global, so a wrong copy never replaces a working runtime.
    if !gridcraft_script_bun::discover::bun_capable(staged, std::time::Duration::from_secs(3)) {
        let _ = std::fs::remove_file(staged);
        return Err(format!("{shown} is not Bun: it did not answer as Bun (`--version` and Bun's own runtime)."));
    }
    if let Err(e) = replace_file(staged, target) {
        let _ = std::fs::remove_file(staged);
        return Err(e);
    }
    Ok(target.display().to_string())
}

/// A folder inside `dir`, created exclusively for one import and readable only by this user on
/// unix, so nobody else can pre-create its contents.
fn staging_dir(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    for attempt in 0..8 {
        let path = dir.join(format!(".bun-import-{}-{attempt}", std::process::id()));
        match make_private_dir(&path) {
            Ok(()) => return Ok(path),
            // A folder an earlier import of this process left behind: try the next name.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("could not make {}: {e}", path.display())),
        }
    }
    Err(format!("could not make a staging folder in {}", dir.display()))
}

/// Creates one folder nobody else can write: `0700` on unix, the user's own profile on Windows.
fn make_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

/// The temporary name an import is staged under inside its staging folder: the target's file name
/// with `-part` before the extension, so Windows still sees an `.exe` it can start for the
/// version check.
fn staged_path(staging: &std::path::Path, target: &std::path::Path) -> std::path::PathBuf {
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("bun");
    match target.extension().and_then(|e| e.to_str()) {
        Some(ext) => staging.join(format!("{stem}-part.{ext}")),
        None => staging.join(format!("{stem}-part")),
    }
}

/// Copies `source` to `target`, executable, and reports a failed `chmod` instead of ignoring it.
/// `create_new` refuses a path that already exists — a symlink included — instead of writing
/// through it.
fn copy_executable(source: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    let mut from = std::fs::File::open(source).map_err(|e| format!("could not read {}: {e}", source.display()))?;
    {
        let mut to = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)
            .map_err(|e| format!("could not copy Bun to {}: {e}", target.display()))?;
        std::io::copy(&mut from, &mut to).map_err(|e| format!("could not copy Bun to {}: {e}", target.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("could not make Bun executable: {e}"))?;
    }
    Ok(())
}

/// Replaces `target` with `staged`. `fs::rename` replaces the target on every platform
/// (`MOVEFILE_REPLACE_EXISTING` on Windows) and never follows a link at either path, so a failed
/// import leaves the working runtime in place instead of removing it first.
fn replace_file(staged: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    std::fs::rename(staged, target).map_err(|e| format!("could not place Bun at {}: {e}", target.display()))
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
    files: Vec<String>,
}

impl std::fmt::Debug for DesktopArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Destructured without `..`, so a field added later does not compile until it is decided
        // here whether it may appear in diagnostics.
        let Self { control_port, control_token, read_root, write_root, invalid, sample, files } = self;
        f.debug_struct("DesktopArgs")
            .field("control_port", control_port)
            .field("control_token", &control_token.as_ref().map(|_| "<redacted>"))
            .field("read_root", read_root)
            .field("write_root", write_root)
            .field("invalid", invalid)
            .field("sample", sample)
            .field("files", files)
            .finish()
    }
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
    let mut session = Session::new();
    // Office Scripts keep their own folder next to the settings (never in the workbook), and use
    // Bun when this machine has one. The pane can pick one up installed while GridCraft runs.
    // Runs without preferences (agents' test runs) keep no folder of their own either: recording
    // a script would otherwise write into the user's settings folder.
    if let Some(dir) = config_dir().filter(|_| prefs_enabled()) {
        let scripts = dir.join("scripts").display().to_string();
        session.scripts_dir_default = Some(scripts.clone());
        session.scripts_dir = Some(scripts);
    }
    session.script_host = Some(gridcraft_script_bun::script_host());
    if let Some(s) = &sample
        && let Err(e) = session.execute("file.new", json!({"sample": s}))
    {
        log::warn!("sample {s}: {e}");
    }
    let mut app = SheetApp::new(session, services());
    app.watch_desktop_theme();
    // The updater is a stable-only service: a nightly is installed, replaced and updated by the
    // Launcher, so it never checks for one, never prompts and never writes craft-update's state.
    if !nightly {
        app.start_update_check();
    }
    load_prefs(&mut app);
    // Stamp the startup workbook's author from the persisted user name.
    if app.session.documents().is_empty() {
        app.session.new_workbook();
    }
    app.after_engine(); // Show warnings from the sample.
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
    result
}

#[cfg(test)]
mod packaging_tests {
    use crate::{copy_executable, replace_file, save_choices, staged_path, staging_dir};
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

    /// A script export suggests `.osts`, so only that format is offered: the workbook formats
    /// would let Save As write the script's text into an `.xlsx`. Other saves keep the workbook
    /// formats and never offer `.osts`, which has no workbook writer.
    #[test]
    fn a_script_export_offers_only_the_script_format() {
        let (name, offered) = save_choices("My Script.OSTS");
        assert_eq!(name, "My Script.osts");
        assert_eq!(offered, [("Office Script (.osts)", "osts")]);
        let (name, offered) = save_choices("book.xlsx");
        assert_eq!(name, "book.xlsx");
        assert_eq!(offered[0], ("Excel Workbook (.xlsx)", "xlsx"), "the suggested workbook type comes first");
        assert!(offered.iter().all(|(_, x)| *x != "osts"), "a workbook save never offers .osts");
        assert_eq!(offered.len(), 5);
        let (name, offered) = save_choices("report.pdf");
        assert_eq!(name, "report.pdf");
        assert_eq!(offered[0], ("PDF (.pdf)", "pdf"));
        let (name, offered) = save_choices("Book1");
        assert_eq!((name.as_str(), offered[0]), ("Book1.xlsx", ("Excel Workbook (.xlsx)", "xlsx")));
    }

    /// Import Bun stages the file beside the runtime and replaces it only once it is there:
    /// a failed copy never leaves a broken executable where discovery looks, and the staged name
    /// lives where nobody else can pre-create it as a symlink.
    #[test]
    fn an_import_is_staged_alone_and_only_then_replaces_the_runtime() {
        let base = std::env::temp_dir().join(format!("gridcraft-bun-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let target = base.join(gridcraft_script_bun::discover::bun_exe_name());
        std::fs::write(&target, b"old").unwrap();
        let staging = staging_dir(&base).unwrap();
        assert_eq!(staging.parent(), Some(base.as_path()), "the staging folder sits beside the runtime");
        assert_ne!(staging, base);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&staging).unwrap().permissions().mode() & 0o777, 0o700, "only this user can write the staging folder");
        }
        let staged = staged_path(&staging, &target);
        assert_eq!(staged.parent(), Some(staging.as_path()));
        assert_ne!(staged.file_name(), target.file_name());
        let download = base.join("download");
        std::fs::write(&download, b"new").unwrap();
        // A name that already exists — a symlink planted there in the old layout — is refused,
        // never written through.
        std::fs::write(&staged, b"planted").unwrap();
        assert!(copy_executable(&download, &staged).is_err(), "an existing staged path is refused");
        assert_eq!(std::fs::read(&staged).unwrap(), b"planted");
        std::fs::remove_file(&staged).unwrap();
        copy_executable(&download, &staged).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"old", "the old runtime stays until the staged copy is ready");
        replace_file(&staged, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!staged.exists());
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(&base);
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
