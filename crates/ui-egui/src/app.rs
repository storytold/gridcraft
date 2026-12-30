#[cfg(test)]
use super::clock::monotonic_ms;
use super::clock::now_ms;
use super::services::{Chrome, Services};
use super::state::{AfterSave, AutosaveHold, NoticeKind, OpenWindow, PendingSave, SaveAnswer, SaveLossAnswer, SaveRequest, SheetView};
#[cfg(not(target_arch = "wasm32"))]
use super::updates_ui;
use super::{
    CellRef, HashMap, INTERFACE_SCALE_MAX, INTERFACE_SCALE_MIN, Json, Notice, Perf, RangeRef, Session, SheetApp, UiRequest, UiState, backstage,
    clamp_interface_scale, clean_error, control, desktop_theme, dialogs, editor, floating_pictures, formula_bar, formula_locale, grid, i18n, json,
    keytips, macro_ui, panes, pivot_pane, printing, ribbon, tabs, text_box, theme, widgets,
};

mod clipboard;
mod commands;
mod editing;
#[cfg(test)]
pub(crate) use editing::{DRAFT_CODE_HIDDEN, DRAFT_SHEET_GONE};
mod files;
mod fonts;
mod input;
mod keys;
mod prefs;
mod print;
mod quit;
mod view;

impl SheetApp {
    /// Constructs a `SheetApp` with default UI, grid, printing, control and screenshot state and the caller's session and services.
    pub fn new(session: Session, services: Services) -> SheetApp {
        SheetApp {
            session,
            ui: UiState::default(),
            chrome: Chrome::default(),
            views: HashMap::new(),
            editor: None,
            text_box_editor: None,
            dialog: None,
            backstage: None,
            message: None,
            toast: None,
            notice: None,
            services,
            printing: Default::default(),
            print_pages: Default::default(),
            print_feedback_seen: None,
            synthetic: Default::default(),
            ctrl_wheel: false,
            synthetic_pending: false,
            synthetic_injected_at_pass: None,
            applying_synthetic: false,
            quit_within: None,
            close_asked_within: None,
            close_within: Default::default(),
            links_from_synthetic: false,
            control_rx: None,
            #[cfg(not(target_arch = "wasm32"))]
            agents: None,
            #[cfg(not(target_arch = "wasm32"))]
            agent_input: None,
            #[cfg(not(target_arch = "wasm32"))]
            agent_changed: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            agent_seen: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            agent_drafts: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            agent_seen_draft: None,
            grid: grid::GridState {
                last_border: "bottom".into(),
                last_fill: "#FFFF00".into(),
                last_font_color: "#C00000".into(),
                ..Default::default()
            },
            tab_strip_ratio_request: None,
            perf: Perf::default(),
            fonts_ready: false,
            fonts_set: false,
            prepared_fonts: false,
            fonts_bound: Vec::new(),
            fonts_seen: (0, 0),
            fonts_rebind: false,
            fonts_han: None,
            effective_dark: false,
            desktop_theme: desktop_theme::DesktopTheme::default(),
            desktop_dark: None,
            name_box: None,
            keytips: keytips::KeyTips::default(),
            shots: control::Shots::default(),
            capture_epoch: 0,
            capture_geometry: None,
            capture_geometry_from_raw: false,
            selected_object: None,
            chart_cache: Default::default(),
            spark_cache: Default::default(),
            name_volatility: Default::default(),
            clipboard_text_at_copy: None,
            cut_text: None,
            accepted_losses: Default::default(),
            autosave_holds: Default::default(),
            replaced_files: Default::default(),
            autosave_offs: 0,
            autosave_batches: Default::default(),
            after_save: None,
            tab_run: None,
            macros: macro_ui::MacroUi::default(),
            started: now_ms(),
            allow_close: false,
            window_controls: false,
            viewport_commands: Vec::new(),
            bring_forward: false,
            open_switch_windows: false,
            ui_window: None,
            parked: HashMap::new(),
            native_windows: false,
            arrange_windows: None,
            #[cfg(not(target_arch = "wasm32"))]
            updates_rt: Default::default(),
            framework_dialogs: Default::default(),
            framework_host: crate::framework::host(),
        }
    }

    /// One-time context setup: start cataloging the machine's fonts, then install the fonts and
    /// visuals. Workbook-specific fonts are bound later, once the scan is done (see [`logic`]).
    ///
    /// [`logic`]: SheetApp::logic
    pub fn setup_context(ctx: &egui::Context, dark: bool) {
        crate::fonts::start_scan();
        Self::setup_context_for_language(ctx, dark, i18n::Language::En);
    }

    /// Sets up fonts and visuals for a specific persisted interface language.
    pub fn setup_context_for_language(ctx: &egui::Context, dark: bool, language: i18n::Language) {
        #[cfg(target_arch = "wasm32")]
        crate::framework::install_web_fonts(ctx, language);
        #[cfg(not(target_arch = "wasm32"))]
        craft_ui::fonts::load(ctx, theme::font_definitions_for_language(language));
        theme::apply(ctx, dark);
    }

    /// Per-frame logic (control channel, screenshots). Call before `ui`.
    pub fn logic(&mut self, ctx: &egui::Context) {
        self.ensure_text_width(ctx);
        // A keytip control request lives one frame: the ribbon consumes it during `ui`, and
        // anything that never reached a control (collapsed ribbon, tab switch) is dropped. One
        // made with a switch to the control's tab waits, with its window, for the next `ui` of
        // that window.
        self.ui.keytip_invoke = None;
        // Floating pictures' textures go with their workbook, even when no sheet is painted.
        let open: Vec<u64> = self.session.documents().iter().map(|d| d.uid).collect();
        floating_pictures::forget_closed(ctx, &open);
        self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).retain_docs(open.iter().copied());
        self.spark_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).retain_docs(&open);
        self.apply_font_state(ctx);
        if let Some(answer) = self.desktop_theme.take_change() {
            self.desktop_dark = Some(answer);
        }
        self.sync_theme_preference(ctx);
        // The geometry captures are bound to. Native frames recorded it from their fresh
        // `RawInput` in `raw_input_hook` (including hidden logic-only ticks); the epoch is
        // monotonic, so a resize back to the original values is still a new epoch and old pixels
        // are never saved with new geometry.
        let capture_geometry = control::current_capture_geometry(self, ctx);
        control::note_capture_geometry(self, capture_geometry);
        // Drain before admission: completed or timed-out captures release their slots and
        // reservation first, so a new request is never refused for budget that is about to free.
        // Screenshot results, deadlines and geometry validation belong to `logic`; `ui` only
        // issues the capture command (after every widget, so a command cannot be missed).
        control::drain_screenshots(self, ctx);
        control::poll(self, ctx);
        #[cfg(not(target_arch = "wasm32"))]
        control::poll_agents(self, ctx);
        // Printing feedback is polled once per frame, here, so hidden windows and logic-only
        // frames still see worker completion. `ui` and the desktop app no longer poll it.
        self.poll_printing(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        updates_ui::tick(self, ctx);
        // Files read asynchronously (web file picker, dropped files).
        self.poll_async_opens();
        self.autosave(ctx);
        self.update_title(ctx);
        self.request_hidden_paint(ctx);
        // One window always shows a workbook, unless each workbook has a native window of its own
        // (`doc_windows` decides what having none left means).
        if self.session.active().is_none() && !self.native_windows {
            self.session.new_workbook();
        }
        self.follow_active_window();
    }

    /// Window title, next to the close/autosave state: `ViewportCommand::Title` is valid outside a
    /// pass and a control-channel rename while hidden updates it on return.
    fn update_title(&mut self, ctx: &egui::Context) {
        // Native windows get theirs from `doc_windows`.
        if self.native_windows {
            return;
        }
        let Some(d) = self.session.active() else { return };
        let title = format!("{}{}", d.display_title(), if d.is_dirty() { " — Edited" } else { "" });
        let title = crate::channel::window_title(&title);
        if self.grid.last_title.as_deref() != Some(title.as_str()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.grid.last_title = Some(title);
        }
    }

    /// A queued/settling capture with a capturable size and an unapplied synthetic step both need
    /// a real `ui` pass. Once a capture is issued, its `Screenshot` command's own `wants_paint`
    /// paints the hidden window; after that a full hidden pass every frame only wastes CPU. A
    /// minimized request has no size, so no hidden pass can reach issuance: the restore pass issues
    /// it instead. Native eframe honours `RequestPaintWhileHidden`; the web runner does not (hidden
    /// tabs only run `run_logic`), so a hidden web tab queues the work until it is shown again.
    /// This is a shared eframe web follow-up, not a GridCraft-local workaround, and the control
    /// protocol documents the limitation.
    fn request_hidden_paint(&self, ctx: &egui::Context) {
        if !(self.shots.needs_hidden_paint() || self.synthetic_pending || !self.synthetic.is_empty()) {
            return;
        }
        // The web runner has no `RequestPaintWhileHidden`; sending it there only logs an
        // unhandled command. A visible tab still gets the repaint below; a hidden tab keeps the
        // work queued (see the shared eframe follow-up in docs/egui-037-local-followups.md).
        #[cfg(not(target_arch = "wasm32"))]
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
    }

    /// Lays out the whole window.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.fonts_ready || self.fonts_rebind {
            ctx.request_repaint();
            return;
        }
        self.applying_synthetic = self.synthetic_pending && ctx.viewport_id() == egui::ViewportId::ROOT;
        let t0 = now_ms();
        // A script may have switched windows since the last frame.
        self.follow_active_window();
        // This window's key tip request that waited for this frame (its tab or ribbon was just
        // shown); any other window's request was dropped before it.
        self.ui.keytip_invoke = self.ui.keytip_invoke_next.take();
        text_box::before_ui(self, &ctx);
        // Another window came forward without going through a command (which settles drafts
        // first): the draft goes into its own window instead of floating over this one. If its
        // workbook refuses it, its window comes back to the front with the draft open.
        if self.draft_elsewhere() {
            self.commit_edit(0, 0, false, false);
        }
        // The language the widgets translate with this frame (see `i18n::current`).
        i18n::set_current(&ctx, self.ui.language);
        let t = theme::Tokens::get(&ctx);
        // A host can turn the File tab off while Backstage is already open: close it.
        if !self.chrome.file_tab {
            self.backstage = None;
        }
        // Keytips opened the File view (Alt, F): its letters keep working there.
        if self.backstage.is_none() || self.keytips.prefix().is_some() {
            self.ribbon_keys(&ctx);
        }
        if self.chrome.title_bar {
            ribbon::title_bar(self, ui);
        }
        if self.backstage.is_some() {
            // File tab: the Backstage view replaces everything below the title bar.
            self.grid.tab_strip_layout = None;
            backstage::show(self, ui);
        } else {
            ribbon::show(self, ui);
            widgets::notice_bar(self, ui);
            // Python mode edits only in the formula bar: it shows while a Python edit is open,
            // also when the preference hides it.
            if self.session.prefs.formula_bar || self.editor.as_ref().is_some_and(|e| e.python) {
                formula_bar::show(self, ui);
            }
            if self.ui.status_bar {
                tabs::status_bar(self, ui);
            }
            tabs::sheet_tabs(self, ui);
            pivot_pane::show(self, ui);
            panes::show(self, ui);
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.grid_bg)).show(ui, |ui| {
                let g0 = now_ms();
                grid::show(self, ui);
                self.perf.grid_ms = now_ms() - g0;
            });
        }
        tabs::apply_tab_strip_ratio(self, &ctx);
        // An existing message owns Enter/Escape before the underlying dialog.
        // A newly created message is still shown in the same frame (#2189).
        let had_message = self.message.is_some();
        if had_message {
            widgets::message_box(self, &ctx);
        }
        dialogs::show(self, &ctx);
        macro_ui::forget_closed_editor(self);
        macro_ui::question_box(self, &ctx);
        if !had_message {
            widgets::message_box(self, &ctx);
        }
        widgets::toast(self, &ctx);
        // Last, so its resize cursors win over the widgets under the window edges.
        ribbon::window_frame(self, &ctx);
        // The update flow and the framework dialogs run once per frame, in the root window.
        if ctx.viewport_id() == egui::ViewportId::ROOT {
            #[cfg(not(target_arch = "wasm32"))]
            updates_ui::show(self, &ctx);
            self.run_framework_dialogs(ui);
        }
        self.flush_viewport_commands(&ctx);
        // Requests are admitted in `logic`, for the root viewport, so only its pass issues them.
        if ctx.viewport_id() == egui::ViewportId::ROOT {
            control::issue_screenshots(self, &ctx);
        }
        if !ctx.input(|i| i.focused) {
            // Nothing else to do.
        }
        let now = now_ms();
        self.perf.frame_ms = now - t0;
        if self.perf.last > 0.0 {
            let dt = now - self.perf.last;
            if dt > 0.0 {
                self.perf.fps = self.perf.fps * 0.9 + 100.0 / dt;
            }
        }
        self.perf.last = now;
        // The step is applied only after a completed UI pass. A discarded or repeated pass of the
        // same frame must not offer it again (grid sizing calls `ui` more than once per frame);
        // provenance is the injected pass number, so only a pass that missed input handling is
        // re-offered by `raw_input_hook`.
        // Synthetic input reaches the root viewport only (`raw_input_hook`), so its pass consumes it.
        if self.synthetic_pending && ctx.viewport_id() == egui::ViewportId::ROOT {
            self.synthetic.pop_front();
            self.synthetic_pending = false;
            self.synthetic_injected_at_pass = None;
            self.applying_synthetic = false;
        }
    }

    /// Current selection's top-left cell text as A1 (for the Name Box).
    pub fn name_box_text(&self) -> String {
        let Some(d) = self.session.active() else { return String::new() };
        let sel = &d.selection;
        let cur = sel.current();
        // A named range that exactly matches shows its name.
        let sh = d.wb.active();
        if let Some(sh) = sh {
            for n in &d.wb.names {
                let target = n.formula.replace('$', "");
                let (sheet, body) = match target.rsplit_once('!') {
                    Some((s, b)) => (Some(gridcraft_engine::core::unquote_sheet(s)), b.to_string()),
                    None => (None, target.clone()),
                };
                if sheet.as_deref().is_none_or(|s| s.eq_ignore_ascii_case(&sh.name)) && RangeRef::parse(&body) == Some(cur) {
                    return n.name.clone();
                }
            }
        }
        if self.grid.drag_select && !cur.is_single() {
            return format!("{}R x {}C", cur.height(), cur.width());
        }
        sel.active.a1()
    }

    pub(crate) fn flush_viewport_commands(&mut self, ctx: &egui::Context) {
        for command in std::mem::take(&mut self.viewport_commands) {
            if command == egui::ViewportCommand::Close {
                let asked = self.close_asked_within.take();
                self.close_window_within(ctx.viewport_id(), asked);
            }
            ctx.send_viewport_cmd(command);
        }
    }

    /// Notes that native window `viewport` is asked to close by the agent with these folders, or
    /// by the person (`None`). Until the close arrives, another request never widens it.
    pub(crate) fn close_window_within(&mut self, viewport: egui::ViewportId, asked: Option<crate::AgentRoots>) {
        let Some(asked) = asked else { return };
        let within = match self.close_within.get(&viewport) {
            Some(earlier) => control::common_roots(earlier, &asked),
            None => asked,
        };
        self.close_within.insert(viewport, within);
    }

    /// Native window `viewport`'s close arrived: the folders it goes on within, if an agent asked
    /// for it or its input is being applied.
    pub(crate) fn close_arrived(&mut self, viewport: egui::ViewportId) -> Option<crate::AgentRoots> {
        control::roots_to_go_on(self.close_within.remove(&viewport))
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    /// Builds a key-A press or release event without modifiers.
    fn key_event(pressed: bool) -> egui::Event {
        egui::Event::Key { key: egui::Key::A, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    /// Returns a test app with a new workbook and default services.
    fn app() -> SheetApp {
        let mut session = Session::new();
        session.new_workbook();
        SheetApp::new(session, Services::default())
    }

    /// One headless pass; a test has no renderer for the texture atlas delta (0.37 panics when it
    /// is dropped unapplied).
    fn ui_pass(ctx: &egui::Context, raw: egui::RawInput, f: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let mut out = ctx.run_ui(raw, f);
        out.textures_delta.clear();
        out
    }

    #[test]
    /// Only one synthetic step is offered, is not duplicated by a hidden logic-only tick, and press/release remain distinct batches.
    fn a_hidden_logic_tick_keeps_one_unapplied_synthetic_step() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.synthetic.push_back(vec![key_event(true)]);
        app.synthetic.push_back(vec![key_event(false)]);

        let mut first = egui::RawInput::default();
        app.raw_input_hook(&ctx, &mut first);
        assert_eq!(first.events.len(), 1, "only one step is offered");
        assert!(app.synthetic_pending);
        assert_eq!(app.synthetic.len(), 2, "a logic-only frame does not consume the step");

        // eframe carries the unconsumed `RawInput` into the next pass, so the hook offers the step
        // only once; a hidden logic-only tick does not duplicate it or offer the release.
        let mut second = egui::RawInput::default();
        app.raw_input_hook(&ctx, &mut second);
        assert!(second.events.is_empty(), "an unapplied step is not injected a second time");
        assert_eq!(app.synthetic.len(), 2, "press and release stay distinct batches");
    }

    #[cfg(all(unix, not(target_vendor = "apple")))]
    #[test]
    /// A synthetic Ctrl+wheel touch followed by a plain wheel move gets a zero-delta End inserted before the move.
    fn synthetic_wheel_events_end_a_stuck_ctrl_touch() {
        use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, vec2};
        let ctx = egui::Context::default();
        let mut app = app();
        let wheel = |modifiers| Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            source: egui::MouseWheelSource::Unknown,
            delta: vec2(0.0, 3.0),
            phase: TouchPhase::Move,
            modifiers,
        };
        app.synthetic.push_back(vec![wheel(Modifiers::CTRL)]);
        app.synthetic.push_back(vec![wheel(Modifiers::NONE)]);
        let mut raw = egui::RawInput::default();
        app.raw_input_hook(&ctx, &mut raw);
        assert_eq!(raw.events, vec![wheel(Modifiers::CTRL)]);
        // A UI pass applied the first batch.
        app.synthetic.pop_front();
        app.synthetic_pending = false;
        app.synthetic_injected_at_pass = None;
        let mut raw = egui::RawInput::default();
        app.raw_input_hook(&ctx, &mut raw);
        let end = Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            source: egui::MouseWheelSource::Unknown,
            delta: egui::Vec2::ZERO,
            phase: TouchPhase::End,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(raw.events, vec![end, wheel(Modifiers::NONE)]);
    }

    /// Returns raw input with a screen rect at the given size.
    fn raw_with_size(size: egui::Vec2) -> egui::RawInput {
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() }
    }

    #[test]
    /// A font-gated early-returning pass does not lose the queued step; the hook offers it again and a later real pass applies it.
    fn a_font_gated_pass_offers_the_synthetic_step_again() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        ctx.set_fonts(theme::font_definitions());
        let mut app = app();
        app.fonts_ready = true;
        app.fonts_set = true;
        // Binds `session.text_width`, as eframe's first frame does.
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        app.synthetic.push_back(vec![key_event(true)]);

        // The font gate returns before input handling; `begin_pass` has still consumed the events.
        app.fonts_rebind = true;
        let mut raw = raw_with_size(egui::vec2(900.0, 700.0));
        app.raw_input_hook(&ctx, &mut raw);
        assert_eq!(raw.events.len(), 1);
        let _ = ui_pass(&ctx, raw, |ui| app.ui(ui));
        assert!(app.synthetic_pending, "the early-returning pass did not apply the step");
        assert_eq!(app.synthetic.len(), 1, "the step is still queued");

        // A completed pass that did not apply it made the hook offer it again for a real pass.
        app.fonts_rebind = false;
        let mut raw = raw_with_size(egui::vec2(900.0, 700.0));
        app.raw_input_hook(&ctx, &mut raw);
        assert_eq!(raw.events.len(), 1, "the step is not lost across the font gate");
        let _ = ui_pass(&ctx, raw, |ui| app.ui(ui));
        assert!(!app.synthetic_pending);
        assert!(app.synthetic.is_empty(), "the real UI pass applied the step");
    }

    #[test]
    /// A language-driven font rebuild waits while a synthetic step is pending and proceeds once it is clear.
    fn a_pending_step_delays_a_font_change() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.fonts_ready = true;
        app.fonts_han = Some(theme::HanOrder::Chinese);
        app.ui.language = i18n::Language::Ja;
        app.synthetic.push_back(vec![key_event(true)]);
        app.synthetic_pending = true;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(app.fonts_ready, "the font rebuild waits for the pass that applies the step");
        app.synthetic.clear();
        app.synthetic_pending = false;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!app.fonts_ready, "without pending input the language rebuild proceeds");
    }

    #[test]
    /// Logic ticks see fresh viewport and DPI information; resizing back to the original size still advances the capture epoch.
    fn a_hidden_logic_tick_sees_fresh_viewport_info_and_keeps_the_epoch_monotonic() {
        /// Runs one logic tick with the requested width and native scale.
        fn tick(ctx: &egui::Context, app: &mut SheetApp, width: f32, native_ppp: f32) {
            let mut raw =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0))), ..Default::default() };
            if let Some(viewport) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
                viewport.inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0)));
                viewport.native_pixels_per_point = Some(native_ppp);
            }
            let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
        }
        let ctx = egui::Context::default();
        let mut app = app();
        tick(&ctx, &mut app, 800.0, 2.0);
        let first = app.capture_geometry.expect("the first logic tick records the geometry");
        assert_eq!(first.viewport, Some(egui::vec2(800.0, 400.0)));
        assert_eq!(first.pixels_per_point, 2.0, "native scale times the interface zoom");
        tick(&ctx, &mut app, 900.0, 2.0);
        let resized = app.capture_geometry.expect("geometry");
        assert_eq!(resized.viewport, Some(egui::vec2(900.0, 400.0)), "run_logic's ViewportInfo is the fresh size");
        let epoch = app.capture_epoch;
        tick(&ctx, &mut app, 800.0, 2.0);
        assert_eq!(app.capture_geometry.map(|g| g.viewport), Some(Some(egui::vec2(800.0, 400.0))));
        assert!(app.capture_epoch > epoch, "resizing back is still a new epoch: old pixels must not be saved");
    }

    #[test]
    /// A resize and a resize back both advance the capture epoch.
    fn the_capture_epoch_changes_even_when_the_geometry_returns() {
        /// Runs one UI pass at the requested width.
        fn tick(ctx: &egui::Context, app: &mut SheetApp, width: f32) {
            let raw =
                egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0))), ..Default::default() };
            let _ = ui_pass(ctx, raw, |ui| app.logic(ui.ctx()));
        }
        let ctx = egui::Context::default();
        let mut app = app();
        tick(&ctx, &mut app, 800.0);
        let base = app.capture_epoch;
        tick(&ctx, &mut app, 900.0);
        let changed = app.capture_epoch;
        assert!(changed > base, "a resize increments the capture epoch");
        tick(&ctx, &mut app, 800.0);
        assert!(app.capture_epoch > changed, "resizing back is still a new epoch: old pixels must not be saved");
    }

    /// Extracts title viewport commands from a logic output.
    fn titles(out: &egui::LogicOutput) -> Vec<String> {
        out.viewport_commands
            .values()
            .flatten()
            .filter_map(|c| match c {
                egui::ViewportCommand::Title(title) => Some(title.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    /// A hidden logic tick saves a dirty file-backed workbook once and clears its dirty state.
    fn a_logic_only_tick_autosaves_a_dirty_workbook_once() {
        let ctx = egui::Context::default();
        let mut app = app();
        let dir = std::env::temp_dir().join(format!("gridcraft-logic-autosave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("autosave.xlsx");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
        app.ui.autosave = true;
        app.session.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
        // The change has waited out the AutoSave delay.
        make_autosave_due(&mut app);

        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(path.exists(), "a hidden logic-only tick saves a dirty workbook with a file");
        assert!(!app.session.active().unwrap().is_dirty(), "the save clears the dirty state");
        std::fs::remove_file(&path).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!path.exists(), "the same change is not saved a second time");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lets the active workbook's AutoSave batch wait out the delay, so the next tick saves it.
    fn make_autosave_due(app: &mut SheetApp) {
        let uid = app.session.active().unwrap().uid;
        make_doc_autosave_due(app, uid);
    }

    fn make_doc_autosave_due(app: &mut SheetApp, uid: u64) {
        let run = app.session.documents().iter().find(|d| d.uid == uid).unwrap().unsaved_run();
        app.autosave_batches.insert(uid, crate::grid::AutosaveBatch { run, since: monotonic_ms() - files::AUTOSAVE_DELAY_MS - 1.0 });
    }

    /// A test app whose workbook has an .xlsx file in a fresh folder, with AutoSave on.
    fn autosaving_app(name: &str) -> (SheetApp, std::path::PathBuf) {
        let mut app = app();
        let dir = std::env::temp_dir().join(format!("gridcraft-autosave-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.xlsx");
        app.session.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
        app.ui.autosave = true;
        (app, path)
    }

    #[test]
    /// One change is not saved at once: AutoSave waits for more changes or for its delay.
    fn autosave_waits_after_a_single_change() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("single");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!path.exists(), "a single fresh change is not saved yet");
        assert!(app.session.active().unwrap().is_dirty());
        assert!(app.autosave_batches.contains_key(&app.session.active().unwrap().uid), "the change waits in a batch");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// A burst of changes is saved without waiting for the delay.
    fn autosave_saves_a_burst_of_changes_at_once() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("burst");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!path.exists(), "the first change alone waits");
        for row in 2..=files::AUTOSAVE_EDITS {
            app.run("cell.set", serde_json::json!({"cell": format!("A{row}"), "input": "1"})).unwrap();
            let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        }
        assert!(path.exists(), "enough changes in a row are saved before the delay");
        assert!(!app.session.active().unwrap().is_dirty(), "the save covers every change of the burst");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// The title bar tells apart changes still waiting to be saved, a saved file, and a workbook
    /// AutoSave cannot write to, and shows nothing while AutoSave is off.
    fn autosave_status_follows_the_unsaved_changes() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("status");
        let clean = app.autosave_status();
        app.begin_edit(Some("typing".into()), false);
        assert_ne!(app.autosave_status(), clean, "nor does a cell being typed read as saved");
        app.editor = None;
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        let waiting = app.autosave_status();
        assert_ne!(waiting, clean, "unsaved changes read differently from a saved file");
        make_autosave_due(&mut app);
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert_eq!(app.autosave_status(), clean, "once AutoSave has saved, it reads as saved again");

        app.session.active_mut().unwrap().path = None;
        let no_file = app.autosave_status();
        assert!(no_file.is_some() && no_file != clean && no_file != waiting, "a workbook without a file is not shown as saved or saving");
        app.ui.autosave = false;
        assert_eq!(app.autosave_status(), None, "nothing is shown while AutoSave is off");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// Turning AutoSave on for a workbook without an .xlsx file asks where to save it first.
    fn turning_autosave_on_asks_to_save_a_workbook_without_a_file() {
        let dir = std::env::temp_dir().join(format!("gridcraft-autosave-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let picked = dir.join("picked");

        // No way to pick a file (the web build): AutoSave stays off and says why.
        let mut web = app();
        web.toggle_autosave();
        assert!(!web.ui.autosave, "nothing to save to, so AutoSave stays off");
        assert!(web.message.is_some(), "the user is told why");

        // The save is cancelled: AutoSave stays off.
        let mut cancelled = app();
        cancelled.services.pick_save = Some(Box::new(|_| None));
        cancelled.toggle_autosave();
        assert!(!cancelled.ui.autosave, "a cancelled save leaves AutoSave off");

        // A file is picked: the workbook is saved there as .xlsx and AutoSave turns on.
        let mut chosen = app();
        let to = picked.to_string_lossy().into_owned();
        chosen.services.pick_save = Some(Box::new(move |_| Some(to.clone())));
        chosen.toggle_autosave();
        let saved = dir.join("picked.xlsx");
        assert!(saved.exists(), "the workbook is saved where the user chose");
        assert!(chosen.ui.autosave, "AutoSave turns on once the workbook has a file");
        chosen.toggle_autosave();
        assert!(!chosen.ui.autosave, "turning it off needs no file");

        // The preference is on, but this workbook has no file: the switch shows off, and
        // clicking it asks where to save this workbook rather than turning AutoSave off.
        let mut fresh = app();
        fresh.ui.autosave = true;
        assert!(!fresh.autosave_active(), "a workbook without a file is not shown as autosaving");
        let to = dir.join("fresh").to_string_lossy().into_owned();
        fresh.services.pick_save = Some(Box::new(move |_| Some(to.clone())));
        fresh.toggle_autosave();
        assert!(dir.join("fresh.xlsx").exists(), "clicking the switch saves the workbook first");
        assert!(fresh.autosave_active(), "and then AutoSave is on for it");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// Turning AutoSave on for a workbook without a file goes on through the question its Save As
    /// asks about what the .xlsx file can't keep: Save Anyway saves it and turns AutoSave on;
    /// cancelling, or saving as a GridCraft workbook (.json) instead, leaves it off.
    fn turning_autosave_on_goes_on_through_the_save_loss_question() {
        let dir = std::env::temp_dir().join(format!("gridcraft-autosave-loss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let asking = |name: &str| {
            let mut app = app();
            app.run("pageLayout.pageSetup", serde_json::json!({"excluded": true})).unwrap();
            let to = dir.join(name).to_string_lossy().into_owned();
            app.services.pick_save = Some(Box::new(move |_| Some(to.clone())));
            app.toggle_autosave();
            assert!(!app.ui.autosave, "nothing is saved yet: the save asks first");
            assert!(app.after_save.is_none(), "the question took the request along");
            let pending = app.dialog.as_ref().and_then(|d| d.pending_save()).unwrap();
            (app, pending)
        };

        let (mut anyway, pending) = asking("anyway");
        assert!(anyway.answer_save_loss(SaveLossAnswer::Anyway, pending, &egui::Context::default()));
        assert!(dir.join("anyway.xlsx").exists(), "Save Anyway saves the workbook as .xlsx");
        assert!(anyway.ui.autosave, "and AutoSave turns on once it has that file");

        let (mut cancelled, pending) = asking("cancelled");
        assert!(cancelled.answer_save_loss(SaveLossAnswer::Cancel, pending, &egui::Context::default()));
        assert!(!cancelled.ui.autosave, "a cancelled question leaves AutoSave off");

        let (mut json, pending) = asking("json");
        assert!(json.answer_save_loss(SaveLossAnswer::Json, pending, &egui::Context::default()));
        assert!(dir.join("json.json").exists(), "the workbook is saved as .json");
        assert!(!json.ui.autosave, "AutoSave stays off: it saves only to an .xlsx file");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// A Save in the middle of a burst of changes ends their batch: a single change after it starts
    /// a new one and waits, rather than being counted with the changes already saved.
    fn a_manual_save_starts_a_new_autosave_batch() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("manual");
        for row in 1..files::AUTOSAVE_EDITS {
            app.run("cell.set", serde_json::json!({"cell": format!("A{row}"), "input": "1"})).unwrap();
        }
        app.run("file.save", serde_json::json!({})).unwrap();
        let saved = std::fs::read(&path).unwrap();
        app.run("cell.set", serde_json::json!({"cell": "B1", "input": "after"})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert_eq!(std::fs::read(&path).unwrap(), saved, "one change after the Save waits for its own batch");
        assert!(app.session.active().unwrap().is_dirty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// A second window on a workbook keeps its AutoSave batch: changes made in either window count
    /// toward the same batch.
    fn autosave_counts_changes_in_every_window_of_a_workbook() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("windows");
        let half = files::AUTOSAVE_EDITS / 2;
        for row in 1..=files::AUTOSAVE_EDITS {
            if row == half + 1 {
                app.run("view.newWindow", serde_json::json!({})).unwrap();
                let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
            }
            app.run("cell.set", serde_json::json!({"cell": format!("A{row}"), "input": "1"})).unwrap();
            let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        }
        assert!(path.exists(), "the changes made in both windows make one batch, saved in full");
        assert!(!app.session.active().unwrap().is_dirty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// A workbook left for another one is still saved once its batch is due, and the workbook in
    /// front stays in front.
    fn autosave_saves_a_workbook_that_is_not_in_front() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("behind");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        let first = app.session.active().unwrap().uid;
        app.run("file.new", serde_json::json!({})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let (front, window) = (app.session.active().unwrap().uid, app.session.active_window());
        assert_ne!(front, first, "a new workbook is in front");
        assert!(!path.exists(), "the first workbook's single change still waits");

        make_doc_autosave_due(&mut app, first);
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(path.exists(), "the workbook behind is saved at its deadline");
        assert!(app.session.documents().iter().any(|d| d.uid == first && !d.is_dirty()));
        assert_eq!(app.session.active().map(|d| d.uid), Some(front), "the workbook in front stays in front");
        assert_eq!(app.session.active_window(), window);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// A workbook behind that AutoSave can't save turns AutoSave off, and the window in front says
    /// so, naming that workbook.
    fn a_failed_save_of_a_workbook_behind_is_said_in_front() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("behind-fails");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        let first = app.session.active().unwrap().uid;
        app.run("file.new", serde_json::json!({})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let front = app.session.active().unwrap().uid;
        // A message is already on screen in front.
        app.message = Some(("Open".into(), "That file could not be opened.".into()));
        // Its folder is gone: the save can't write the file.
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        make_doc_autosave_due(&mut app, first);
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!app.ui.autosave, "AutoSave is turned off");
        assert_eq!(app.session.active().map(|d| d.uid), Some(front), "the workbook in front stays in front");
        let (title, text) = app.message.clone().expect("the window in front says why");
        assert_eq!(title, "Open", "the message already on screen stays");
        assert!(text.starts_with("That file could not be opened."), "{text}");
        assert!(text.contains("AutoSave was turned off because book.xlsx"), "it names the workbook that failed: {text}");
    }

    #[test]
    /// Cells typed between two ticks reach the engine without `SheetApp::run`, and count in full.
    fn autosave_counts_typed_cells_between_ticks() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("typed");
        for _ in 0..files::AUTOSAVE_EDITS {
            app.begin_edit(Some("1".into()), false);
            assert!(app.commit_edit(1, 0, false, false));
        }
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(path.exists() && !app.session.active().unwrap().is_dirty(), "the burst is saved without waiting");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// Undoing back to the saved workbook ends the batch: a new change waits its own delay, also
    /// when both happen between two ticks.
    fn an_undo_to_the_saved_workbook_starts_a_new_autosave_batch() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("undone");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        make_autosave_due(&mut app);
        app.run("edit.undo", serde_json::json!({})).unwrap();
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "2"})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!path.exists() && app.session.active().unwrap().is_dirty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// Closing a workbook closes its other windows: with a cell being typed in one, it asks.
    fn closing_asks_while_another_window_of_the_workbook_has_a_draft() {
        let (mut app, path) = autosaving_app("other-window");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        let first = app.session.active_window().unwrap();
        app.begin_edit(Some("typing".into()), false);
        let uid = app.session.active().unwrap().uid;
        app.session.execute("view.newWindow", serde_json::json!({})).unwrap();
        app.follow_active_window();
        assert_ne!(app.session.active_window(), Some(first));
        assert_eq!(app.other_window_with_draft(uid), first.into());
        make_autosave_due(&mut app);
        let ctx = egui::Context::default();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(!path.exists(), "a batch waits for it too, or the workbook would close as saved");
        app.run("file.close", serde_json::json!({"document": true})).unwrap();
        assert_eq!(app.session.documents().len(), 1);
        assert!(!path.exists());
        assert_eq!(app.other_window_with_draft(uid), first.into(), "the draft is still there");
        // Answering Save enters it first.
        assert!(app.answer_save_changes(SaveAnswer::Save, false, &ctx));
        assert!(app.session.documents().is_empty());
        let saved = gridcraft_engine::io::open_bytes("book.xlsx", &std::fs::read(&path).unwrap()).unwrap().0;
        let sheet = saved.active().unwrap();
        assert_eq!(sheet.value(gridcraft_engine::core::CellRef::new(0, 0)), gridcraft_engine::core::Value::text("typing"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// A request to show the Save Changes dialog shows it: only closing saves and closes.
    fn showing_the_save_changes_dialog_closes_nothing() {
        let (mut app, path) = autosaving_app("dialog-only");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        app.run("ui.dialog", serde_json::json!({"name": "saveChanges"})).unwrap();
        assert!(!path.exists() && app.session.documents().len() == 1);
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// What saving a workbook behind says about it waits in that workbook's window.
    fn a_save_notice_of_a_workbook_behind_stays_in_its_window() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("behind-notice");
        let rows = serde_json::json!([["Region", "Customer"], ["East", "Alice"], ["West", "Alice"]]);
        app.run("range.setValues", serde_json::json!({"range": "A1", "values": rows})).unwrap();
        let pivot = serde_json::json!({"source": "Sheet1!$A$1:$B$3", "destination": "Sheet1!D3", "rows": ["Region"], "values": ["Customer"]});
        app.run("insert.pivotTable", pivot).unwrap();
        app.run("pivot.valueSettings", serde_json::json!({"index": 0, "func": "distinctCount"})).unwrap();
        app.message = None;
        let (first, window) = (app.session.active().unwrap().uid, app.session.active_window().unwrap());
        app.run("file.new", serde_json::json!({})).unwrap();
        make_doc_autosave_due(&mut app, first);
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(path.exists());
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        assert!(app.message.is_none(), "the workbook in front has no such PivotTable: {:?}", app.message);
        app.show_window(window);
        assert!(app.message.as_ref().is_some_and(|(_, text)| text.contains("Distinct Count")), "{:?}", app.message);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// Turning AutoSave on for a CSV suggests an .xlsx name, so accepting it gives AutoSave a file.
    fn turning_autosave_on_suggests_an_xlsx_file_for_a_csv() {
        let (mut app, path) = autosaving_app("csv");
        let dir = path.parent().unwrap().to_path_buf();
        app.ui.autosave = false;
        app.session.active_mut().unwrap().path = Some(dir.join("data.csv").to_string_lossy().into_owned());
        let to = dir.clone();
        app.services.pick_save = Some(Box::new(move |suggested| Some(to.join(suggested).to_string_lossy().into_owned())));
        app.toggle_autosave();
        assert!(app.autosave_active() && dir.join("data.xlsx").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    /// A request to turn AutoSave on that waits for a question is dropped when the save it asked
    /// for fails, or when AutoSave is turned off meanwhile.
    fn a_waiting_request_does_not_turn_autosave_on_after_a_failed_save_or_a_later_off() {
        for fails in [true, false] {
            let (mut app, path) = autosaving_app(if fails { "retry-fails" } else { "superseded" });
            let dir = path.parent().unwrap().to_path_buf();
            app.session.active_mut().unwrap().path = None;
            app.run("pageLayout.pageSetup", serde_json::json!({"excluded": true})).unwrap();
            let to = if fails { dir.join("gone").join("b.xlsx") } else { dir.join("b.xlsx") }.to_string_lossy().into_owned();
            app.services.pick_save = Some(Box::new(move |_| Some(to.clone())));
            app.toggle_autosave();
            let pending = app.dialog.as_ref().and_then(|d| d.pending_save()).unwrap();
            if fails {
                // The workbook has got an .xlsx file meanwhile (automation), so only the save's own
                // result tells that it failed.
                app.session.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
                app.ui.autosave = false;
            } else {
                let asked = app.session.active_window().unwrap();
                app.run("file.new", serde_json::json!({})).unwrap();
                app.session.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
                app.toggle_autosave();
                assert!(!app.ui.autosave, "turned off in another workbook");
                app.show_window(asked);
            }
            assert!(app.answer_save_loss(SaveLossAnswer::Anyway, pending, &egui::Context::default()));
            assert_eq!(dir.join("b.xlsx").exists(), !fails);
            assert!(!app.ui.autosave, "fails: {fails}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    /// Two open workbooks with the same file: AutoSave would replace what it saved of the first
    /// with the second, so it leaves both to the person, also on quit.
    fn autosave_leaves_two_workbooks_with_the_same_file_to_the_person() {
        let ctx = egui::Context::default();
        let (mut app, path) = autosaving_app("shared");
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "first"})).unwrap();
        let first = app.session.active().unwrap().uid;
        app.run("file.new", serde_json::json!({})).unwrap();
        // The same file under another spelling.
        std::fs::write(&path, b"").unwrap();
        let spelled = path.parent().unwrap().join(".").join("book.xlsx");
        app.session.active_mut().unwrap().path = Some(spelled.to_string_lossy().into_owned());
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "second"})).unwrap();
        make_doc_autosave_due(&mut app, first);
        make_autosave_due(&mut app);
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        app.continue_quit(&ctx);
        assert_eq!(std::fs::read(&path).unwrap(), b"", "neither is saved over the other");
        assert!(app.session.documents().iter().all(|d| d.is_dirty()));
        assert!(app.ui.autosave && app.notice.as_ref().is_some_and(|n| n.text.contains("same file")), "it says why it waits");
        let held = app.autosave_status();
        app.autosave_holds.clear();
        assert_ne!(held, app.autosave_status(), "a held workbook doesn't read as being saved");
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "quitting asks");
        // Saving the first closes it: the second is still asked about, not saved over it.
        app.dialog = None;
        assert!(app.answer_save_changes(SaveAnswer::Save, true, &ctx));
        let kept = std::fs::read(&path).unwrap();
        assert!(!kept.is_empty() && app.session.documents().len() == 1);
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
        make_autosave_due(&mut app);
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert_eq!(std::fs::read(&path).unwrap(), kept);
        // Nor does it read as saved with its changes undone: the file has the other's version.
        app.run("edit.undo", serde_json::json!({})).unwrap();
        assert!(!app.session.active().unwrap().is_dirty());
        assert_eq!(app.autosave_status(), held);
        assert!(!app.allow_close);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    /// A close that AutoSave saves answers that the workbook closed; one that asks says it waits.
    fn a_close_answers_with_what_became_of_the_workbook() {
        for command in ["file.close", "window.close"] {
            for autosave in [true, false] {
                let (mut app, path) = autosaving_app(&format!("answer-{command}-{autosave}"));
                app.ui.autosave = autosave;
                app.run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
                let answer = app.run(command, serde_json::json!({})).unwrap();
                assert_eq!(answer["closed"], serde_json::json!(autosave), "{command}: {answer}");
                assert_eq!(app.session.documents().is_empty(), autosave, "{command}");
                let _ = std::fs::remove_dir_all(path.parent().unwrap());
            }
        }
    }

    #[test]
    /// The title is sent on the first tick and after a rename, but not on every unchanged frame.
    fn a_logic_only_tick_updates_the_title_once_per_change() {
        let ctx = egui::Context::default();
        let mut app = app();
        let first = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let title = app.session.active().unwrap().display_title().to_string();
        let expected = format!("{title}{}", if app.session.active().unwrap().is_dirty() { " — Edited" } else { "" });
        assert_eq!(titles(&first), [expected], "the first logic tick titles the window");
        let second = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert!(titles(&second).is_empty(), "an unchanged title is not sent every frame");

        app.session.active_mut().unwrap().title = "Renamed".into();
        let third = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        let expected = format!("Renamed{}", if app.session.active().unwrap().is_dirty() { " — Edited" } else { "" });
        assert_eq!(titles(&third), [expected], "a rename while hidden updates the title");
    }

    #[test]
    /// A hidden tick surfaces a failed print job in the app message.
    fn a_logic_only_tick_polls_printing_feedback() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.printing.printers.push(crate::printing::Printer::new("Queue").is_default(true));
        app.run("ui.printSettings", serde_json::json!({"printer": "Queue"})).unwrap();
        app.services.print_native = Some(Box::new(|_, _| {
            let (sender, receiver) = std::sync::mpsc::channel();
            sender.send(Err("printer is offline".into())).unwrap();
            receiver
        }));
        app.run("ui.printSubmit", serde_json::json!({})).unwrap();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        assert_eq!(app.printing.message, Some(crate::printing::Feedback::Failed("printer is offline".into())));
        assert!(app.message.as_ref().is_some_and(|(_, text)| text.contains("printer is offline")), "logic surfaces the failure");
    }

    #[test]
    /// Pending synthetic input makes logic request a real hidden paint.
    fn a_pending_synthetic_step_requests_a_hidden_paint() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.synthetic.push_back(vec![key_event(true)]);
        app.synthetic_pending = true;
        let out = ui_pass(&ctx, egui::RawInput::default(), |ui| app.logic(ui.ctx()));
        let painted = out
            .viewport_output
            .get(&ctx.viewport_id())
            .is_some_and(|output| output.commands.iter().any(|c| matches!(c, egui::ViewportCommand::RequestPaintWhileHidden)));
        assert!(painted, "logic must ask for a real UI pass while a synthetic step is unapplied");
    }
}
