use super::{SheetApp, theme};
use crate::fonts;
#[cfg(not(target_arch = "wasm32"))]
use gridcraft_engine::core::Value;

/// Observes painted text shapes at the end of every pass so any non-Latin script rendered in any
/// widget (cells, editors, dialogs, language picker, charts, secondary windows) triggers a single
/// lazy load of that script's system fallback face on the next frame.
#[cfg(not(target_arch = "wasm32"))]
mod script_watch {
    use super::theme::{FallbackScripts, HanOrder};

    pub(super) struct ScriptWatch {
        pub(super) seen: FallbackScripts,
        /// Scripts active in the context's current `FontDefinitions`.
        pub(super) active: FallbackScripts,
        /// Han order of the current `FontDefinitions`.
        pub(super) han: HanOrder,
        /// Ephemeral measurer used only when AutoFit measures an unloaded script before egui can
        /// activate the rebuilt font set on the next pass. Dropped once the new set activates.
        pub(super) measure_cache: Option<(FallbackScripts, egui::epaint::Fonts)>,
    }

    impl Default for ScriptWatch {
        fn default() -> Self {
            Self { seen: FallbackScripts::EMPTY, active: FallbackScripts::EMPTY, han: HanOrder::Chinese, measure_cache: None }
        }
    }

    impl egui::Plugin for ScriptWatch {
        fn debug_name(&self) -> &'static str {
            "gridcraft.script_watch"
        }

        fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
            if self.seen == FallbackScripts::ALL {
                return;
            }
            let mut found = FallbackScripts::EMPTY;
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut found);
                if found == FallbackScripts::ALL {
                    break;
                }
            }
            let next = self.seen | found;
            if next != self.seen {
                self.seen = next;
                ctx.request_repaint();
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
    }

    fn collect(shape: &egui::Shape, out: &mut FallbackScripts) {
        match shape {
            egui::Shape::Text(t) => {
                *out |= FallbackScripts::of_text(&t.galley.job.text);
            }
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect(s, out);
                    if *out == FallbackScripts::ALL {
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn ensure(ctx: &egui::Context) {
        if ctx.plugin_opt::<ScriptWatch>().is_none() {
            ctx.add_plugin(ScriptWatch::default());
        }
    }

    pub(super) fn seen(ctx: &egui::Context) -> FallbackScripts {
        ctx.plugin_opt::<ScriptWatch>().map_or(FallbackScripts::EMPTY, |h| h.lock().seen)
    }

    /// Records scripts and Han order queued for activation and clears any stale measure cache.
    pub(super) fn prepare(ctx: &egui::Context, scripts: FallbackScripts, han: HanOrder) {
        if let Some(h) = ctx.plugin_opt::<ScriptWatch>() {
            let mut w = h.lock();
            w.seen |= scripts;
            w.han = han;
            w.measure_cache = None;
        }
    }

    /// Marks `scripts` and `han` as active in `ctx` and releases any ephemeral AutoFit measurer.
    pub(super) fn mark_active(ctx: &egui::Context, scripts: FallbackScripts, han: HanOrder) {
        if let Some(h) = ctx.plugin_opt::<ScriptWatch>() {
            let mut w = h.lock();
            w.seen |= scripts;
            w.active = scripts;
            w.han = han;
            w.measure_cache = None;
        }
    }
}

/// Measures `text` for AutoFit. When `text` needs a system fallback script that is not yet active
/// in `ctx` (for example, a cell beyond the bounded startup scan), loads that script into an
/// ephemeral measurer so the very first AutoFit gets the real width (even mid-pass, when egui
/// defers `set_fonts` until the next pass) and schedules the script for `ctx`'s next frame.
#[cfg(not(target_arch = "wasm32"))]
fn measure_cell_text_width(ctx: &egui::Context, text: &str, font: &gridcraft_engine::model::Font, exact: bool) -> f32 {
    let needed = theme::FallbackScripts::of_text(text);
    if needed.is_empty() {
        return theme::cell_text_width(ctx, text, font, exact);
    }
    let Some(handle) = ctx.plugin_opt::<script_watch::ScriptWatch>() else {
        return theme::cell_text_width(ctx, text, font, exact);
    };
    let family = theme::cell_family(&font.name, font.bold, font.italic);
    let id = egui::FontId::new(font.size * 96.0 / 72.0, family);
    let ppp = ctx.pixels_per_point();
    let (target, han, need_repaint) = {
        let mut watch = handle.lock();
        if watch.active.contains(needed) {
            drop(watch);
            return theme::cell_text_width(ctx, text, font, exact);
        }
        let next_seen = watch.seen | needed;
        let need_repaint = next_seen != watch.seen;
        watch.seen = next_seen;
        if let Some((cached, ref mut fonts)) = watch.measure_cache
            && cached.contains(needed)
        {
            let width = theme::measure_in_fonts(&mut fonts.with_pixels_per_point(ppp), text, id, exact);
            drop(watch);
            if need_repaint {
                ctx.request_repaint();
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            return width.unwrap_or_else(|| gridcraft_engine::cmd::format::approx_text_width(text, font.size, font.bold));
        }
        (watch.active | watch.seen, watch.han, need_repaint)
    };
    if need_repaint {
        ctx.request_repaint();
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    let (options, mut defs) = ctx.fonts(|f| (*f.options(), f.definitions().clone()));
    theme::add_fallback_scripts(&mut defs, han, target);
    let mut fonts = egui::epaint::Fonts::new(options, defs);
    let width = theme::measure_in_fonts(&mut fonts.with_pixels_per_point(ppp), text, id, exact);
    {
        let mut watch = handle.lock();
        if !watch.active.contains(target) {
            watch.measure_cache = Some((target, fonts));
        }
    }
    width.unwrap_or_else(|| gridcraft_engine::cmd::format::approx_text_width(text, font.size, font.bold))
}

impl SheetApp {
    /// Test-harness setup: mark a deterministic font set (see
    /// [`theme::pinned_font_definitions`]) as already installed, so the first `logic` pass neither
    /// starts the host font scan nor replaces the harness's pinned set. Production uses
    /// [`Self::setup_context`] instead.
    #[doc(hidden)]
    pub fn use_prepared_fonts(&mut self) {
        self.prepared_fonts = true;
        self.fonts_ready = true;
        self.fonts_set = true;
        self.fonts_rebind = false;
        self.fonts_han = Some(theme::HanOrder::of(self.ui.language));
        self.fonts_bound = self.used_fonts();
        self.fonts_seen = self.fonts_key();
        self.fonts_scripts = theme::FallbackScripts::EMPTY;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.fonts_scripts_seen = self.fonts_seen;
        }
    }

    /// The font names the open workbooks use: every style's font plus the theme's heading/body
    /// fonts. These are the families [`fonts`] binds an installed file for. Every workbook's, as
    /// each may be showing in a window of its own.
    pub fn used_fonts(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for d in self.session.documents() {
            names.extend(d.wb.styles.iter().map(|(_, s)| s.font.name.clone()));
            names.push(d.wb.theme.major_font.clone());
            names.push(d.wb.theme.minor_font.clone());
            // Text boxes and shapes name their own typefaces.
            names.extend(d.wb.sheets.iter().flat_map(|sh| sh.shapes.iter().filter_map(|s| s.format.font.clone())));
        }
        names
    }

    /// The open workbooks' (uid, revision), folded: [`Self::used_fonts`] changes only with it.
    fn fonts_key(&self) -> (u64, u64) {
        self.session
            .documents()
            .iter()
            .fold((0u64, 0u64), |(uid, rev), d| (uid.wrapping_mul(31).wrapping_add(d.uid), rev.wrapping_mul(31).wrapping_add(d.revision)))
    }

    /// Bounded scan of open workbooks (titles, sheet names, shapes, and the leading stored cells of
    /// each active sheet) so opening a non-Latin workbook loads its script fallback before the first
    /// frame paints; anything deeper or in dialogs/editors is caught by `script_watch`.
    #[cfg(not(target_arch = "wasm32"))]
    fn workbook_scripts(&self) -> theme::FallbackScripts {
        const CELL_SCAN_LIMIT: usize = 256;
        const SPILL_SCAN_LIMIT: usize = 64;
        let mut scripts = theme::FallbackScripts::EMPTY;
        for d in self.session.documents() {
            scripts |= theme::FallbackScripts::of_text(&d.display_title());
            for sh in &d.wb.sheets {
                scripts |= theme::FallbackScripts::of_text(&sh.name);
                for sp in &sh.shapes {
                    scripts |= theme::FallbackScripts::of_text(&sp.text);
                }
            }
            if let Some(sh) = d.wb.active() {
                for (_, cell) in sh.cells.iter().take(CELL_SCAN_LIMIT) {
                    if let Value::Text(t) = &cell.value {
                        scripts |= theme::FallbackScripts::of_text(t);
                    }
                    if let Some(f) = &cell.formula {
                        scripts |= theme::FallbackScripts::of_text(&f.text);
                    }
                    if scripts == theme::FallbackScripts::ALL {
                        return scripts;
                    }
                }
                for value in sh.spill.values().take(SPILL_SCAN_LIMIT) {
                    if let Value::Text(t) = value {
                        scripts |= theme::FallbackScripts::of_text(t);
                    }
                    if scripts == theme::FallbackScripts::ALL {
                        return scripts;
                    }
                }
            }
            if scripts == theme::FallbackScripts::ALL {
                return scripts;
            }
        }
        scripts
    }

    /// All non-Latin script fallbacks needed so far (monotonic across the session so an already
    /// loaded script is never dropped and reloaded).
    fn needed_scripts(&mut self, ctx: &egui::Context) -> theme::FallbackScripts {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            theme::FallbackScripts::EMPTY
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.fonts_scripts == theme::FallbackScripts::ALL {
                return theme::FallbackScripts::ALL;
            }
            let mut scripts = self.fonts_scripts | theme::FallbackScripts::of_language(self.ui.language) | script_watch::seen(ctx);
            let key = self.fonts_key();
            if key != self.fonts_scripts_seen {
                self.fonts_scripts_seen = key;
                scripts |= self.workbook_scripts();
            }
            scripts
        }
    }

    /// Installs the text-width closure once, on the first frame.
    pub(super) fn ensure_text_width(&mut self, ctx: &egui::Context) {
        if self.session.text_width.is_some() {
            return;
        }
        let ctx = ctx.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let measure = move |text: &str, font: &gridcraft_engine::model::Font, exact: bool| measure_cell_text_width(&ctx, text, font, exact);
        #[cfg(target_arch = "wasm32")]
        let measure = move |text: &str, font: &gridcraft_engine::model::Font, exact: bool| theme::cell_text_width(&ctx, text, font, exact);
        self.session.text_width = Some(std::sync::Arc::new(measure));
    }

    /// Applies the font gates: a language Han-order change, startup/prepared fonts, lazy script
    /// fallbacks and workbook font binding. Every branch keeps its one-frame paint gate.
    pub(super) fn apply_font_state(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.prepared_fonts {
            script_watch::ensure(ctx);
        }
        // A pending synthetic step owns the next real `ui` pass: `ui` returns at the font gate
        // before it handles input, so a font change requested now would consume the step without
        // applying it. Delay the change one frame; the hidden-paint request keeps it coming.
        let defer_font_change = self.synthetic_pending || !self.synthetic.is_empty();
        if !defer_font_change && self.fonts_han.is_some_and(|han| han != theme::HanOrder::of(self.ui.language)) {
            self.fonts_ready = false;
            self.fonts_set = false;
        }
        if !self.fonts_ready {
            self.start_font_setup(ctx);
        } else if self.fonts_rebind {
            // A font-set change made last frame is active now.
            self.fonts_rebind = false;
            self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
            #[cfg(not(target_arch = "wasm32"))]
            if !self.prepared_fonts {
                script_watch::mark_active(ctx, self.fonts_scripts, theme::HanOrder::of(self.ui.language));
            }
        } else if !defer_font_change && !self.prepared_fonts {
            self.rebind_fonts(ctx);
        }
    }

    /// Applies the pending font set. New fonts apply from the next frame on: paint nothing until
    /// then. Startup always proceeds: without it a queued step would be re-offered forever.
    fn start_font_setup(&mut self, ctx: &egui::Context) {
        if self.fonts_set {
            self.fonts_ready = true;
            // The new set is active now: chart text was measured with the old one.
            self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
            #[cfg(not(target_arch = "wasm32"))]
            if !self.prepared_fonts {
                script_watch::mark_active(ctx, self.fonts_scripts, theme::HanOrder::of(self.ui.language));
            }
            return;
        }
        if self.prepared_fonts {
            craft_ui::fonts::load(ctx, theme::pinned_font_definitions());
            theme::apply(ctx, self.ui.dark);
        } else {
            // The web build keeps its own stack, which fetches served faces on demand.
            #[cfg(target_arch = "wasm32")]
            SheetApp::setup_context_for_language(ctx, self.ui.dark, self.ui.language);
            #[cfg(not(target_arch = "wasm32"))]
            {
                let scripts = self.needed_scripts(ctx);
                craft_ui::fonts::load(ctx, theme::font_definitions_with_scripts(self.ui.language, &[], scripts));
                theme::apply(ctx, self.ui.dark);
                self.fonts_scripts = scripts;
                script_watch::prepare(ctx, scripts, theme::HanOrder::of(self.ui.language));
            }
        }
        self.fonts_set = true;
        // The rebuilt set has no workbook fonts yet: bind them again once it is active.
        self.fonts_bound.clear();
        self.fonts_seen = (0, 0);
        self.fonts_han = Some(theme::HanOrder::of(self.ui.language));
        ctx.request_repaint();
    }

    /// Rebuilds the font set when a newly needed non-Latin script appears or when the open
    /// workbooks' installed fonts change (once the background font scan has finished). Adding fonts
    /// re-applies the font set, which egui activates at the next pass, so skip this frame's paint
    /// (same one-frame cost as startup).
    fn rebind_fonts(&mut self, ctx: &egui::Context) {
        let scripts = self.needed_scripts(ctx);
        let scripts_changed = scripts != self.fonts_scripts;

        let seen = self.fonts_key();
        let mut used_changed = false;
        let used = if fonts::scan_done() && seen != self.fonts_seen {
            let used = self.used_fonts();
            self.fonts_seen = seen;
            if used != self.fonts_bound {
                used_changed = true;
            }
            used
        } else {
            self.fonts_bound.clone()
        };

        if !scripts_changed && !used_changed {
            return;
        }
        craft_ui::fonts::load(ctx, theme::font_definitions_with_scripts(self.ui.language, &used, scripts));
        self.fonts_bound = used;
        self.fonts_scripts = scripts;
        #[cfg(not(target_arch = "wasm32"))]
        script_watch::prepare(ctx, scripts, theme::HanOrder::of(self.ui.language));
        self.fonts_rebind = true;
        ctx.request_repaint();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod lazy_fallback_tests {
    use super::*;
    use crate::i18n::Language;
    use gridcraft_engine::Session;
    use serde_json::json;

    fn run_frames(ctx: &egui::Context, app: &mut SheetApp, count: usize, mut extra: impl FnMut(&mut egui::Ui)) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0))), ..Default::default() };
        for _ in 0..count {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                app.logic(ui.ctx());
                app.ui(ui);
                extra(ui);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    /// Starting in English with Latin content loads no CJK/Thai/Hebrew/Arabic system fallbacks;
    /// adding non-Latin text in cells, painted UI or language switches loads only the needed scripts
    /// and preserves HanOrder switching.
    fn app_loads_system_script_fallbacks_lazily_on_demand() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        let mut session = Session::new();
        session.new_workbook();
        session.execute("cell.set", json!({"cell":"A1", "value":"Hello 2026"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());

        // Startup in English with Latin text: no script fallbacks loaded.
        run_frames(&ctx, &mut app, 3, |_| {});
        assert_eq!(app.fonts_scripts, theme::FallbackScripts::EMPTY);
        ctx.fonts(|f| {
            let data = &f.definitions().font_data;
            for key in ["sys-cjk-han-ja", "sys-cjk-han-zh", "sys-cjk-hangul", "sys-thai", "sys-hebrew", "sys-arabic", "sys-devanagari"] {
                assert!(!data.contains_key(key), "startup eagerly loaded {key}");
            }
        });

        // Setting Thai text in a cell loads only Thai (not CJK/Hebrew/Arabic).
        app.session.execute("cell.set", json!({"cell":"B1", "value":"ทดสอบ"})).unwrap();
        run_frames(&ctx, &mut app, 3, |_| {});
        assert_eq!(app.fonts_scripts, theme::FallbackScripts::THAI);
        ctx.fonts(|f| {
            let data = &f.definitions().font_data;
            for key in ["sys-cjk-han-ja", "sys-cjk-han-zh", "sys-cjk-hangul", "sys-hebrew", "sys-arabic"] {
                assert!(!data.contains_key(key), "Thai cell unexpectedly loaded {key}");
            }
        });

        // Painted UI text outside the workbook (e.g. a dialog or language picker) triggers lazy loading via output_hook.
        run_frames(&ctx, &mut app, 4, |ui| {
            ui.label("עברית");
        });
        assert_eq!(app.fonts_scripts, theme::FallbackScripts::THAI | theme::FallbackScripts::HEBREW);
        ctx.fonts(|f| {
            let data = &f.definitions().font_data;
            assert!(!data.contains_key("sys-cjk-han-ja") && !data.contains_key("sys-cjk-han-zh"), "Hebrew UI unexpectedly loaded Han");
        });

        // Switching UI language to Japanese loads Han in Japanese order, and switching to Chinese flips HanOrder.
        app.ui.language = Language::Ja;
        run_frames(&ctx, &mut app, 3, |_| {});
        assert!(app.fonts_scripts.contains(theme::FallbackScripts::HAN));
        assert_eq!(app.fonts_han, Some(theme::HanOrder::Japanese));
        ctx.fonts(|f| {
            let chain = f.definitions().families.get(&egui::FontFamily::Proportional).expect("proportional");
            if let (Some(ja), Some(zh)) = (chain.iter().position(|k| k == "sys-cjk-han-ja"), chain.iter().position(|k| k == "sys-cjk-han-zh")) {
                assert!(ja < zh, "Japanese UI must order sys-cjk-han-ja before sys-cjk-han-zh");
            }
        });

        app.ui.language = Language::Zh;
        run_frames(&ctx, &mut app, 3, |_| {});
        assert_eq!(app.fonts_han, Some(theme::HanOrder::Chinese));
        ctx.fonts(|f| {
            let chain = f.definitions().families.get(&egui::FontFamily::Proportional).expect("proportional");
            if let (Some(ja), Some(zh)) = (chain.iter().position(|k| k == "sys-cjk-han-ja"), chain.iter().position(|k| k == "sys-cjk-han-zh")) {
                assert!(zh < ja, "Chinese UI must order sys-cjk-han-zh before sys-cjk-han-ja");
            }
        });
    }

    #[test]
    /// AutoFit on cells past the 256-cell startup scan limit loads only the needed script fallback
    /// before measuring, so the very first AutoFit (both out-of-pass and mid-pass) stores the exact
    /// same width as a repeat AutoFit after the script activates in egui.
    fn autofit_past_startup_scan_limit_loads_fallback_before_measuring() {
        const THAI: &str = "ทดสอบความกว้างของคอลัมน์ภาษาไทยยาวมาก";
        const HAN: &str = "测试超过启动扫描限制的中文列宽自动调整文本";

        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        let mut session = Session::new();
        session.new_workbook();
        let mut rows: Vec<Vec<&str>> = vec![vec!["x", "y"]; 300];
        rows.push(vec![THAI, HAN]);
        session.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
        let mut app = SheetApp::new(session, Default::default());

        // Startup stays lazy: row 301 is past the 256-cell scan limit, so no script fallbacks load.
        run_frames(&ctx, &mut app, 3, |_| {});
        assert_eq!(app.fonts_scripts, theme::FallbackScripts::EMPTY);

        // First AutoFit on column A (Thai in A301), invoked directly.
        app.run("home.autofitColumnWidth", json!({"cols": "A:A"})).unwrap();
        let first_thai_width = app.session.active().unwrap().wb.active().unwrap().col_width(0);
        assert_eq!(script_watch::seen(&ctx), theme::FallbackScripts::THAI);

        // Next frames activate Thai in egui and drop the ephemeral measure cache.
        run_frames(&ctx, &mut app, 3, |_| {});
        assert_eq!(app.fonts_scripts, theme::FallbackScripts::THAI);
        assert!(ctx.plugin_opt::<script_watch::ScriptWatch>().is_some_and(|h| h.lock().measure_cache.is_none()));

        // A repeat AutoFit with Thai active in egui produces the exact same width.
        app.run("home.autofitColumnWidth", json!({"cols": "A:A"})).unwrap();
        let second_thai_width = app.session.active().unwrap().wb.active().unwrap().col_width(0);
        assert_eq!(first_thai_width, second_thai_width, "first AutoFit must match post-activation AutoFit for Thai");

        // Mid-pass AutoFit on column B (Han in B301), after `app.ui` has already laid out text in
        // this pass (as header double-click and ribbon buttons do).
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
            app.run("home.autofitColumnWidth", json!({"cols": "B:B"})).unwrap();
        });
        out.textures_delta.clear();
        let first_han_width = app.session.active().unwrap().wb.active().unwrap().col_width(1);
        assert_eq!(script_watch::seen(&ctx), theme::FallbackScripts::THAI | theme::FallbackScripts::HAN);

        // Next frames activate Han in egui; unrelated scripts stay unloaded.
        run_frames(&ctx, &mut app, 3, |_| {});
        assert_eq!(app.fonts_scripts, theme::FallbackScripts::THAI | theme::FallbackScripts::HAN);
        assert!(ctx.plugin_opt::<script_watch::ScriptWatch>().is_some_and(|h| h.lock().measure_cache.is_none()));
        ctx.fonts(|f| {
            let data = &f.definitions().font_data;
            for key in ["sys-cjk-hangul", "sys-hebrew", "sys-arabic", "sys-devanagari"] {
                assert!(!data.contains_key(key), "AutoFit unexpectedly loaded {key}");
            }
        });

        app.run("home.autofitColumnWidth", json!({"cols": "B:B"})).unwrap();
        let second_han_width = app.session.active().unwrap().wb.active().unwrap().col_width(1);
        assert_eq!(first_han_width, second_han_width, "mid-pass first AutoFit must match post-activation AutoFit for Han");

        // When a Thai or Han fallback face is installed, the stored widths cover the drawn text + padding.
        let (thai_id, han_id) = {
            let doc = app.session.active().unwrap();
            let sh = doc.wb.active().unwrap();
            let font_a = &doc.wb.styles.get(sh.style_id(gridcraft_engine::core::CellRef::new(300, 0))).font;
            let font_b = &doc.wb.styles.get(sh.style_id(gridcraft_engine::core::CellRef::new(300, 1))).font;
            (
                egui::FontId::new(font_a.size * 96.0 / 72.0, theme::cell_family(&font_a.name, font_a.bold, font_a.italic)),
                egui::FontId::new(font_b.size * 96.0 / 72.0, theme::cell_family(&font_b.name, font_b.bold, font_b.italic)),
            )
        };
        if ctx.fonts_mut(|f| THAI.chars().all(|c| f.has_glyph(&thai_id, c))) {
            let drawn = ctx.fonts_mut(|f| f.layout_no_wrap(THAI.to_owned(), thai_id, egui::Color32::BLACK).size().x);
            assert!(first_thai_width >= drawn + 6.0, "Thai AutoFit {first_thai_width} narrower than drawn {drawn} + 6");
        }
        if ctx.fonts_mut(|f| HAN.chars().all(|c| f.has_glyph(&han_id, c))) {
            let drawn = ctx.fonts_mut(|f| f.layout_no_wrap(HAN.to_owned(), han_id, egui::Color32::BLACK).size().x);
            assert!(first_han_width >= drawn + 6.0, "Han AutoFit {first_han_width} narrower than drawn {drawn} + 6");
        }
    }
}
