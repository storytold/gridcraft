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
use craft_ui::fonts::{I18nScripts, SystemFonts, UiFonts};
use craft_ui::runtime::commands::{CommandInput, CommandSet as _, QuitCommand};
use craft_ui::runtime::env::{RootEnv, Scale};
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

/// The runtime's first font stack: egui's bundled faces and no installed system fonts. GridCraft's own definitions
/// ([`SheetApp::setup_context_for_language`]) replace it before anything is drawn.
fn ui_fonts() -> UiFonts<'static> {
    UiFonts::new(&SCRIPTS).system_fonts(SystemFonts::Off)
}

fn install_with(ctx: &egui::Context, shell: ShellInfo, windows: Arc<dyn WindowSystem>) -> Result<(), String> {
    let spec = craft_ui::InstallSpec::new(shell, windows).app_id(APP_ID);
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
    let (i18n, problems) = craft_i18n::I18n::from_owned([("pt".to_owned(), String::new(), PRINT_PANEL_PT_BR.to_owned())], &["pt"]);
    for problem in problems {
        log::warn!("framework i18n: {problem}");
    }
    Arc::new(
        Host::builder(AppInfo { id: "gridcraft", name: "GridCraft", version: env!("CARGO_PKG_VERSION") })
            .icon_png(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.gridcraft.png"))
            .i18n(Arc::new(i18n))
            .build(),
    )
}

/// Keyed rows consumed by craft-print through the shared craft-host.
const PRINT_PANEL_PT_BR: &str = "\
@id\tprintPanel.title\tConfigurações de impressão\n\
@id\tprintPanel.printer\tImpressora\n\
@id\tprintPanel.selectPrinter\tSelecionar uma impressora\n\
@id\tprintPanel.refresh\tAtualizar\n\
@id\tprintPanel.copies\tCópias\n\
@id\tprintPanel.printerDefault\tImpressora padrão\n\
@id\tprintPanel.duplex\tFrente e verso\n\
@id\tprintPanel.oneSided\tSomente um lado\n\
@id\tprintPanel.longEdge\tBorda longa\n\
@id\tprintPanel.shortEdge\tBorda curta\n\
@id\tprintPanel.grayscale\tEscala de cinza\n\
@id\tprintPanel.printInGrayscale\tImprimir em escala de cinza\n\
@id\tprintPanel.printSettings\tConfigurações de impressão…\n\
@id\tprintPanel.orientation\tOrientação\n\
@id\tprintPanel.portrait\tRetrato\n\
@id\tprintPanel.landscape\tPaisagem\n\
@id\tprintPanel.pageInDriver\tdefinido nas Configurações de impressão…\n\
@id\tprintPanel.setup\tConfigurar…\n\
@id\tprintPanel.collate\tAgrupar\n\
@id\tprintPanel.properties\tPropriedades…\n\
@id\tprintPanel.saveAsPdf\tSalvar como PDF\n\
@id\tprintPanel.defaultMark\t(padrão)\n\
@id\tprintPanel.finding\tProcurando impressoras…\n\
@id\tprintPanel.searchPrinters\tPesquisar impressoras\n\
@id\tprintPanel.noPrintersMatch\tNenhuma impressora encontrada.\n";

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
        if let Some(i18n) = self.framework_host.i18n()
            && let lang = i18n.from_code(self.ui.language.code()).unwrap_or(craft_i18n::Lang::EN)
            && self.framework_host.lang() != lang
        {
            self.framework_host = Arc::new(self.framework_host.with_lang(lang));
        }
        let mode = if self.effective_dark { craft_theme::Mode::Dark } else { craft_theme::Mode::Light };
        let mut root = RootEnv::new().mode(mode).scale(Scale::new(self.ui.zoom_factor()));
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

/// Declares the grid `id`, drawn in this pass, as the window's document canvas. Tab, the edit chords and the
/// clipboard events stay in egui's input for GridCraft's shortcuts, as do the arrows, Enter and the page keys.
pub(crate) fn host_canvas(ctx: &egui::Context, id: egui::Id) {
    const KEYS: KeyUse = KeyUse::CANVAS.with_keep(KeepKeys::Tab).with_edits(EditSet::ALL);
    craft_ui::runtime::focus::host_canvas(ctx, id, KEYS);
}

/// Whether Escape was pressed in this pass: from egui while one of GridCraft's own widgets or popups has the
/// keyboard, otherwise the window's cancel, which the runtime routes to no component. Leaves it for later readers.
pub(crate) fn escape_pressed(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Escape)) || window_cancel(ctx, false)
}

/// Takes a plain Escape pressed in this pass, from egui or as the window's cancel: no later reader sees it.
pub(crate) fn consume_escape(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || take_window_cancel(ctx)
}

/// Takes the window's cancel (an Escape while nothing has framework focus) when it is there: no later reader sees it.
pub(crate) fn take_window_cancel(ctx: &egui::Context) -> bool {
    window_cancel(ctx, true)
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
