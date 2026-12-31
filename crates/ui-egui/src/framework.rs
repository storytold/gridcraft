//! The craft-ui runtime, hosted from GridCraft's own eframe `App` (craft-libs docs/craft-framework.md, section 2.2).
//! The desktop app calls [`install`] once, [`SheetApp::before_input`] in `raw_input_hook`, [`SheetApp::close_path`]
//! last in `logic`, and [`before_ui`] first in `ui`; the browser build and tests install with [`install_headless`].
//! The framework dialogs run on [`SheetApp::framework_dialogs`] after GridCraft's own UI.
//!
//! The runtime takes Escape, Tab and the clipboard events for the whole window unless one of GridCraft's own egui
//! widgets has the keyboard. The window's Escape is read with [`escape_pressed`] and taken with [`consume_escape`];
//! the grid is declared to the runtime with [`host_canvas`], which keeps Tab, the edit chords and the clipboard
//! events in egui's input for GridCraft's shortcuts. A grid that holds egui focus keeps Escape and the clipboard
//! events in egui as one of GridCraft's own widgets does.

use std::sync::{Arc, OnceLock};

use craft_host::target::ShellInfo;
use craft_host::{AppInfo, Host};
use craft_keymap::Overrides;
#[cfg(target_arch = "wasm32")]
use craft_ui::fonts::FontFetcher;
#[cfg(any(target_arch = "wasm32", test))]
use craft_ui::fonts::{Emoji, Family, FontRef};
use craft_ui::fonts::{I18nScripts, SystemFonts, UiFonts};
use craft_ui::runtime::commands::{CommandInput, CommandSet as _, QuitCommand};
use craft_ui::runtime::env::Scale;
use craft_ui::runtime::focus::{EditSet, KeepKeys, KeyUse};
use craft_ui::runtime::frame::{self, FrameInput, FrameOutput};
use craft_ui::runtime::keys::{Intent, with_window_intents};
use craft_ui::runtime::open::{self, OpenRequest};
use craft_ui::shell::embed;
use craft_window::system::WindowSystem;

use crate::SheetApp;

/// Each pass of the root window, first in `App::ui`: hands the runtime the native window it answers the hit test of
/// (Windows) and fits the window to its monitor once.
#[cfg(not(target_arch = "wasm32"))]
pub use craft_ui::shell::embed::before_ui;

/// The id every OS window of the app carries, as the main window's builder sets it.
const APP_ID: &str = "ai.storyteller.gridcraft";

/// The scripts of the interface languages, for the font stack.
static SCRIPTS: I18nScripts = I18nScripts;

/// The runtime's first font stack: egui's bundled faces and no installed system fonts. On native,
/// GridCraft's own definitions ([`SheetApp::setup_context_for_language`]) replace it before
/// anything is drawn.
fn ui_fonts() -> UiFonts<'static> {
    UiFonts::new(&SCRIPTS).system_fonts(SystemFonts::Off)
}

/// The web build's interface font stack: GridCraft's named role families, the embedded
/// `WEB_ALLOWED` craft-fonts faces, and the `WEB_SERVED` Indic faces fetched on demand through a
/// [`FontFetcher`].
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn web_ui_fonts_with(
    language: crate::i18n::Language,
    embedded: &[craft_fonts_build::EmbeddedFace],
    served: &[craft_fonts_build::ServedFace],
) -> UiFonts<'static> {
    use crate::theme::{CELL, CELL_BOLD, CELL_BOLD_ITALIC, CELL_ITALIC, MATH, MATH_BOLD, MATH_ITALIC, MONO, SERIF, UI, UI_BOLD};
    let mut emoji = Emoji::default();
    emoji.monochrome = craft_ui::fonts::noto_emoji();
    UiFonts::new(&SCRIPTS)
        .ui_language(language.code())
        .craft_faces(embedded)
        .served_faces(served)
        .family(Family::named(UI))
        .family(Family::named(UI_BOLD).weight(600))
        .family(Family::named(CELL))
        .family(Family::named(CELL_BOLD).weight(700))
        .family(Family::named(CELL_ITALIC))
        .family(Family::named(CELL_BOLD_ITALIC).weight(700))
        .family(Family::named(SERIF))
        .family(Family::named(MONO).monospaced())
        .family(Family::named(MATH))
        .family(Family::named(MATH_ITALIC))
        .family(Family::named(MATH_BOLD).weight(700))
        .egui_face(
            "Hack",
            &[
                FontRef::proportional(),
                FontRef::named(UI),
                FontRef::named(UI_BOLD),
                FontRef::named(CELL),
                FontRef::named(CELL_BOLD),
                FontRef::named(CELL_ITALIC),
                FontRef::named(CELL_BOLD_ITALIC),
                FontRef::named(SERIF),
                FontRef::named(MATH),
                FontRef::named(MATH_ITALIC),
                FontRef::named(MATH_BOLD),
            ],
        )
        .emoji(emoji)
        .system_fonts(SystemFonts::Off)
}

/// The web build's interface font stack using the faces embedded and served by this build.
#[cfg(target_arch = "wasm32")]
fn web_ui_fonts(language: crate::i18n::Language, fetcher: Option<Arc<dyn FontFetcher>>) -> UiFonts<'static> {
    static EMBEDDED: OnceLock<Vec<craft_fonts_build::EmbeddedFace>> = OnceLock::new();
    let embedded = EMBEDDED.get_or_init(crate::theme::craft_embedded_faces);
    let fonts = web_ui_fonts_with(language, embedded, crate::theme::SERVED_FONTS);
    match fetcher {
        Some(fetcher) => fonts.fetcher(fetcher),
        None => fonts,
    }
}

/// Whether the web font stack of this build has a face for `language`'s script, embedded or
/// fetched on demand. A build without craft-fonts has none for the Indian scripts.
#[cfg(target_arch = "wasm32")]
pub fn web_covers(language: crate::i18n::Language) -> bool {
    covers(&web_ui_fonts(language, None), language)
}

#[cfg(any(target_arch = "wasm32", test))]
fn covers(fonts: &UiFonts<'static>, language: crate::i18n::Language) -> bool {
    fonts.stack().covers_language(language.code(), false)
}

/// The fetcher installed by [`install_web`], reused by [`install_web_fonts`] so the first logic
/// pass (`start_font_setup`) and later language switches keep on-demand font loading wired.
#[cfg(target_arch = "wasm32")]
static WEB_FETCHER: OnceLock<Arc<dyn FontFetcher>> = OnceLock::new();

/// Reinstalls the web font stack for `language`, keeping the [`FontFetcher`] installed by
/// [`install_web`] so served Indic faces keep fetching on demand after `start_font_setup` or a
/// language switch.
#[cfg(target_arch = "wasm32")]
pub(crate) fn install_web_fonts(ctx: &egui::Context, language: crate::i18n::Language) {
    let fonts = web_ui_fonts(language, WEB_FETCHER.get().cloned());
    let _ = fonts.install(ctx);
}

/// Records each viewport's focused egui widget at the start of every pass, before Craft's
/// `RuntimePlugin` processes Tab/F6, so modeless dialogs know what held focus before Tab moved it.
struct PreFocusPlugin;

impl egui::Plugin for PreFocusPlugin {
    fn debug_name(&self) -> &'static str {
        "gridcraft.pre_focus"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        let focused = ctx.memory(|m| m.focused());
        let pass = ctx.cumulative_pass_nr();
        let key = pre_focus_key(ctx);
        ctx.data_mut(|d| d.insert_temp(key, (pass, focused)));
    }
}

fn pre_focus_key(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("gridcraft.pre_focus").with(ctx.viewport_id())
}

fn sheet_grid_key(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("gridcraft.sheet_grid_id").with(ctx.viewport_id())
}

fn register_pre_focus(ctx: &egui::Context) {
    if ctx.plugin_opt::<PreFocusPlugin>().is_none() {
        ctx.add_plugin(PreFocusPlugin);
    }
}

/// Installs the runtime and the web font stack with `fetcher` on the browser canvas's context,
/// once, before the first pass.
#[cfg(target_arch = "wasm32")]
pub fn install_web(ctx: &egui::Context, fetcher: Arc<dyn FontFetcher>, language: crate::i18n::Language) {
    let _ = WEB_FETCHER.set(Arc::clone(&fetcher));
    let spec = craft_ui::InstallSpec::new(ShellInfo::default(), Arc::new(craft_window::system::NoWindows)).app_id(APP_ID);
    let fonts = web_ui_fonts(language, Some(fetcher));
    register_pre_focus(ctx);
    if let Err(error) = embed::install(ctx, spec, &fonts) {
        log::warn!("the UI runtime could not be installed: {error}");
    }
}

fn install_with(ctx: &egui::Context, shell: ShellInfo, windows: Arc<dyn WindowSystem>) -> Result<(), String> {
    let spec = craft_ui::InstallSpec::new(shell, windows).app_id(APP_ID);
    register_pre_focus(ctx);
    embed::install(ctx, spec, &ui_fonts()).map(drop).map_err(|error| format!("the UI runtime could not be installed: {error}"))
}

/// Installs the runtime on the desktop window's context, once, before the first pass. GridCraft draws its own title
/// bar (and, where the desktop leaves the frame to the app, its own window buttons), so no frame decision is handed
/// over and the runtime answers no hit test of the window.
#[cfg(not(target_arch = "wasm32"))]
pub fn install(ctx: &egui::Context) -> Result<(), String> {
    let shell = ShellInfo::default().backend(craft_host::target::Backend::from_env());
    install_with(ctx, shell, Arc::new(craft_window::system::SystemWindows))
}

/// Installs the runtime on a context with no native window of its own: the browser build's canvas and test windows.
pub fn install_headless(ctx: &egui::Context) {
    if let Err(error) = install_with(ctx, ShellInfo::default(), Arc::new(craft_window::system::NoWindows)) {
        log::warn!("{error}");
    }
}

/// Who GridCraft is to the framework's dialogs (the update dialogs show its name and icon).
pub(crate) fn host() -> Arc<Host> {
    Arc::new(
        Host::builder(AppInfo { id: "gridcraft", name: "GridCraft", version: env!("CARGO_PKG_VERSION") })
            .icon_png(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.gridcraft.png"))
            .build(),
    )
}

/// GridCraft quits through its own Quit (the macOS app menu, the last window closing, an update's restart), which
/// asks about every unsaved workbook in its window, and Ctrl+Q is no quit key on Windows and Linux (Excel's Quick
/// Analysis), so the framework's `window.quit` is unbound. Overrides are keyed by command id, which the command set
/// gives.
fn command_overrides() -> Arc<Overrides> {
    static OVERRIDES: OnceLock<Arc<Overrides>> = OnceLock::new();
    OVERRIDES
        .get_or_init(|| {
            let mut overrides = Overrides::new();
            overrides.insert(QuitCommand::Quit.id(), Vec::new());
            Arc::new(overrides)
        })
        .clone()
}

impl SheetApp {
    /// The framework's part of `App::raw_input_hook`, once per frame before the first pass: runs the requests the
    /// passes made (links and files), takes what the runtime gathered since the last frame and gives the coming
    /// passes the root values (theme mode, interface scale). It is `embed::before_input` with GridCraft's link
    /// route in `run_request`.
    pub fn before_input(&mut self, ctx: &egui::Context) {
        let mut output = frame::take_output(ctx);
        let from_synthetic = std::mem::take(&mut self.links_from_synthetic);
        for request in std::mem::take(&mut output.opened) {
            if let Err(error) = self.run_request(ctx, &request, from_synthetic) {
                output.open_failures.push((request, error));
            }
        }
        frame::set_input(ctx, self.frame_input(output));
    }

    /// Runs one request the passes made. A link goes to the host's `open_url`, and only from input the user gave:
    /// a control-channel step cannot open one, and a link must be `http`, `https` or `mailto`. Without a host
    /// `open_url`, and for files, the framework's runner opens the request.
    fn run_request(&self, ctx: &egui::Context, request: &OpenRequest, from_synthetic: bool) -> Result<(), String> {
        match request {
            OpenRequest::Url { url, .. } => {
                if from_synthetic {
                    return Err(format!("control-channel input cannot open {url:?}"));
                }
                if !matches!(gridcraft_engine::links::classify(url.as_str()), gridcraft_engine::links::LinkKind::External(_)) {
                    return Err(format!("Only http, https and mailto links open, not {url:?}"));
                }
                match &self.services.open_url {
                    Some(open_url) => {
                        open_url(url.as_str());
                        Ok(())
                    }
                    None => open::run(ctx, request),
                }
            }
            _ => open::run(ctx, request),
        }
    }

    /// The root values of this frame. GridCraft registers no commands with the runtime (it unbinds the framework's
    /// quit, [`command_overrides`]) and lets it toggle no chrome, so the output carries nothing it acts on. The
    /// interface scale is the Interface Size preference: the runtime is the one writer of egui's zoom factor.
    fn frame_input(&mut self, _output: FrameOutput) -> FrameInput {
        let mut root = crate::controls::palette::environment(self.effective_dark).scale(Scale::new(self.ui.zoom_factor()));
        // GridCraft's rule for every text field, the framework's ones included (the print page's Copies): Escape
        // leaves the field, and only the next Escape reaches the view (it closes File).
        root.escape_leaves_fields = true;
        FrameInput::new(root).commands(CommandInput::new().overrides(command_overrides())).host(Arc::clone(&self.framework_host))
    }

    /// The framework's part of `App::logic`, last, after GridCraft's own logic and the native windows': the root
    /// window's close path, decided by [`SheetApp::close_decision`].
    pub fn close_path(&mut self, ctx: &egui::Context) {
        embed::logic(ctx, || self.close_decision(ctx));
    }

    /// The framework dialogs open on [`SheetApp::framework_dialogs`], once per frame after GridCraft's own UI.
    pub(crate) fn run_framework_dialogs(&mut self, ui: &mut egui::Ui) {
        // A link a pass with control-channel input queues must not open: `before_input` reads this flag.
        self.links_from_synthetic |= self.synthetic_pending;
        self.framework_dialogs.run(ui);
    }
}

/// Records the active viewport's sheet grid widget id so modeless dialog Tab handling knows when
/// Tab started on the sheet grid rather than in a task pane or toolbar.
pub(crate) fn note_sheet_grid(ctx: &egui::Context, id: egui::Id) {
    let pass = ctx.cumulative_pass_nr();
    let key = sheet_grid_key(ctx);
    ctx.data_mut(|d| d.insert_temp(key, (pass, id)));
}

/// Whether `id` is the active viewport's sheet grid widget from this or the previous pass.
pub(crate) fn is_sheet_grid(ctx: &egui::Context, id: egui::Id) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let key = sheet_grid_key(ctx);
    ctx.data(|d| d.get_temp::<(u64, egui::Id)>(key)).is_some_and(|(recorded, grid_id)| grid_id == id && recorded <= pass && pass <= recorded + 1)
}

/// The widget that held egui focus at the start of this pass before Craft processed Tab/F6, or
/// `None` if [`PreFocusPlugin`] has not recorded this pass.
pub(crate) fn focus_before_pass(ctx: &egui::Context) -> Option<Option<egui::Id>> {
    let pass = ctx.cumulative_pass_nr();
    let key = pre_focus_key(ctx);
    ctx.data(|d| d.get_temp::<(u64, Option<egui::Id>)>(key)).filter(|(recorded, _)| *recorded == pass).map(|(_, focused)| focused)
}

/// Declares the grid `id`, drawn in this pass, as the window's document canvas. Edit chords and
/// clipboard events stay in egui's input for GridCraft's shortcuts, as do arrows, Enter and page
/// keys. `keep_tab` keeps Tab in egui for grid cell navigation when no dialog or popup is open;
/// when false, Craft Tab navigation moves focus out of the grid into the open dialog.
pub(crate) fn host_canvas(ctx: &egui::Context, id: egui::Id, keep_tab: bool) {
    note_sheet_grid(ctx, id);
    let keys = if keep_tab { KeyUse::CANVAS.with_keep(KeepKeys::Tab).with_edits(EditSet::ALL) } else { KeyUse::CANVAS.with_edits(EditSet::ALL) };
    craft_ui::runtime::focus::host_canvas(ctx, id, keys);
}

/// Whether a Craft popup or modal (such as a field's edit menu or an update prompt) was open as
/// this pass started and owns Escape/Enter before GridCraft's own views.
pub(crate) fn craft_overlay_open(ctx: &egui::Context) -> bool {
    craft_ui::runtime::overlay::any_open(ctx, craft_ui::runtime::overlay::OpenFilter::Keys)
}

/// Whether Escape was pressed in this pass: from egui while one of GridCraft's own widgets or popups has the
/// keyboard, otherwise the window's cancel, which the runtime routes to no component. Leaves it for later readers.
pub(crate) fn escape_pressed(ctx: &egui::Context) -> bool {
    !craft_overlay_open(ctx) && (ctx.input(|i| i.key_pressed(egui::Key::Escape)) || window_cancel(ctx, false))
}

/// Takes a plain Escape pressed in this pass, from egui or as the window's cancel: no later reader sees it.
pub(crate) fn consume_escape(ctx: &egui::Context) -> bool {
    !craft_overlay_open(ctx) && (ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || take_window_cancel(ctx))
}

/// Takes the window's cancel (an Escape while nothing has framework focus) when it is there: no later reader sees it.
pub(crate) fn take_window_cancel(ctx: &egui::Context) -> bool {
    !craft_overlay_open(ctx) && window_cancel(ctx, true)
}

/// Whether the window's cancel is there and untaken; `take` takes it.
fn window_cancel(ctx: &egui::Context, take: bool) -> bool {
    let mut pending = false;
    with_window_intents(ctx, false, |intents| {
        pending = if take { intents.take(Intent::Cancel) } else { intents.untaken(&Intent::Cancel) };
        take && pending
    });
    pending
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use craft_ui::dialog::StartupStage;
    use craft_update::{release::Release, stack_dialogs::UpdatePromptDialog};
    use egui_kittest::kittest::Queryable as _;

    use super::*;

    /// The app's frame boundary: `before_input` runs the requests the passes made, as `raw_input_hook` does.
    fn next_frame(harness: &mut egui_kittest::Harness<'_, SheetApp>) {
        let ctx = harness.ctx.clone();
        harness.state_mut().before_input(&ctx);
    }

    #[test]
    fn credit_links_use_the_host_once_and_never_open_from_synthetic_input() {
        use crate::controls::EditorUi as _;
        const URL: &str = "https://github.com/storytold/gridcraft";
        let opened = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&opened);
        let services = crate::Services { open_url: Some(Box::new(move |url| sink.borrow_mut().push(url.to_owned()))), ..Default::default() };
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), services);
        let ctx = egui::Context::default();
        install_headless(&ctx);
        app.before_input(&ctx);
        let mut harness = egui_kittest::Harness::builder().with_context(ctx).build_ui_state(
            |ui, app: &mut SheetApp| {
                ui.web_link("GridCraft", URL);
                app.run_framework_dialogs(ui);
            },
            app,
        );
        harness.run_steps(2);
        for synthetic in [true, false] {
            harness.state_mut().synthetic_pending = synthetic;
            harness.get_by_label("GridCraft").click();
            harness.run();
            next_frame(&mut harness);
            if synthetic {
                assert!(opened.borrow().is_empty());
            }
            assert!(!harness.output().platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::OpenUrl(_))));
        }
        assert_eq!(opened.borrow().as_slice(), [URL]);
    }

    #[test]
    fn startup_release_notes_open_through_the_host() {
        const RELEASE_URL: &str = "https://github.com/storytold/gridcraft/releases/tag/v0.20.0";

        let opened = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&opened);
        let services = crate::Services { open_url: Some(Box::new(move |url| sink.borrow_mut().push(url.to_owned()))), ..Default::default() };
        let mut app = SheetApp::new(gridcraft_engine::Session::new(), services);
        let release = Release { tag: "v0.20.0".into(), html_url: RELEASE_URL.into(), ..Default::default() };
        app.framework_dialogs.enqueue(StartupStage::Update, UpdatePromptDialog::new(release, "0.19.1", false));
        let ctx = egui::Context::default();
        install_headless(&ctx);
        app.before_input(&ctx);
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 600.0)).with_context(ctx).build_ui_state(
            |ui, app: &mut SheetApp| {
                // An earlier widget may also have emitted this URL. It is not the prompt's request.
                ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASE_URL));
                app.run_framework_dialogs(ui);
            },
            app,
        );
        harness.run_steps(4);
        assert!(opened.borrow().is_empty());

        harness.state_mut().synthetic_pending = true;
        harness.get_by_label("What's New").click();
        harness.run();
        next_frame(&mut harness);
        assert!(opened.borrow().is_empty(), "control-channel input cannot open a browser");

        harness.state_mut().synthetic_pending = false;
        harness.get_by_label("What's New").click();
        harness.run();
        next_frame(&mut harness);
        assert_eq!(opened.borrow().as_slice(), [RELEASE_URL]);
        assert!(harness.state().framework_dialogs.is_open::<UpdatePromptDialog>());

        let remaining = harness
            .output()
            .platform_output
            .commands
            .iter()
            .filter(|command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == RELEASE_URL));
        assert_eq!(remaining.count(), 1, "the command from the earlier widget is still pending");
    }
}

#[cfg(test)]
mod font_tests {
    use super::*;
    use crate::theme::{CELL, CELL_BOLD, CELL_BOLD_ITALIC, CELL_ITALIC, MATH, MATH_BOLD, MATH_ITALIC, MONO, SERIF, UI, UI_BOLD};
    use craft_fonts_build::{ServedFace, coverage};
    use craft_ui::fonts::FontRef;

    /// The web app starts in an Indian browser language only when the build serves its script.
    #[test]
    fn an_indian_language_is_covered_only_by_a_served_face_of_its_script() {
        use crate::i18n::Language;
        let scripts: [&'static [&'static str]; 10] =
            [&["Deva"], &["Beng"], &["Deva"], &["Telu"], &["Taml"], &["Gujr"], &["Knda"], &["Mlym"], &["Orya"], &["Guru"]];
        let covered = |language: Language, scripts: &'static [&'static str]| {
            let coverage = Box::leak(coverage::encode(&[(0x0900, 0x0D7F)]).into_boxed_slice());
            let face =
                ServedFace { family: "Served", style: "Regular", scripts, index: 0, url: "fonts/ui/served.ttf", size: 1024, integrity: "", coverage };
            covers(&web_ui_fonts_with(language, &[], &[face]), language)
        };
        for (language, script) in Language::INDIAN.into_iter().zip(scripts) {
            assert!(covered(language, script), "{language:?} is drawn by {script:?}");
            let other: &'static [&'static str] = if script == ["Deva"] { &["Taml"] } else { &["Deva"] };
            assert!(!covered(language, other), "{language:?} is not drawn by {other:?}");
            assert!(!covers(&web_ui_fonts_with(language, &[], &[]), language), "{language:?} without craft-fonts");
        }
    }

    /// The web app draws with this stack alone and binds no other role, so a missing narrow font must keep a role it has.
    #[test]
    fn a_missing_narrow_font_keeps_a_role_of_the_web_stack() {
        let families = web_ui_fonts_with(crate::i18n::Language::En, &[], &[]).stack().flat_definitions().families;
        // The web build binds no extra roles. Native tests can replace the process-wide set at any time.
        for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
            let family = crate::theme::cell_family_with("Made Up Narrow", bold, italic, |_| false);
            assert!(families.contains_key(&family), "the web stack has no {family:?}");
        }
    }

    #[test]
    fn web_ui_fonts_resolves_devanagari_via_served_faces_and_keeps_role_families() {
        let coverage = Box::leak(coverage::encode(&[(0x0900, 0x097F)]).into_boxed_slice());
        let served = [ServedFace {
            family: "Noto Sans Devanagari",
            style: "Regular",
            scripts: &["Deva"],
            index: 0,
            url: "fonts/ui/noto-sans-devanagari/NotoSansDevanagari-Regular.ttf",
            size: 1024,
            integrity: "",
            coverage,
        }];
        let stack = web_ui_fonts_with(crate::i18n::Language::En, &[], &served).stack();
        for role in [UI, UI_BOLD, CELL, CELL_BOLD, CELL_ITALIC, CELL_BOLD_ITALIC, SERIF, MONO, MATH, MATH_ITALIC, MATH_BOLD] {
            assert!(
                stack.flat_definitions().families.contains_key(&egui::FontFamily::Name(role.into())),
                "web stack must keep GridCraft role family {role}"
            );
        }
        assert!(stack.covers_language("hi", false), "served Devanagari face must cover Hindi");
        let sample = "हिन्दी क्षेत्र";
        for family in [FontRef::proportional(), FontRef::named(CELL), FontRef::named(UI)] {
            for ch in sample.chars().filter(|c| !c.is_whitespace()) {
                let faces = stack.downloads_for(&family, ch);
                assert!(
                    faces.iter().any(|f| f.family == "Noto Sans Devanagari"),
                    "{family:?} must resolve {ch:?} from {sample:?} via served_faces, got {faces:?}"
                );
            }
        }
        let empty_stack = web_ui_fonts_with(crate::i18n::Language::En, &[], &[]).stack();
        assert!(!empty_stack.covers_language("hi", false), "without served Devanagari, Hindi is not covered");
        let defs = empty_stack.flat_definitions();
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Name(UI.into()), egui::FontFamily::Name(CELL.into())] {
            let chain = defs.families.get(&family).cloned().unwrap_or_default();
            assert!(chain.iter().any(|k| k == "Hack"), "{family:?} must include Hack fallback: {chain:?}");
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        out.textures_delta.clear();
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Name(UI.into()), egui::FontFamily::Name(CELL.into())] {
            let font = egui::FontId::new(14.0, family.clone());
            assert!(ctx.fonts_mut(|f| f.has_glyph(&font, '📋')), "{family:?} must render 📋 via monochrome Noto Emoji");
            assert!(ctx.fonts_mut(|f| f.has_glyph(&font, '▸')), "{family:?} must render ▸ via Hack fallback");
        }
    }
}
