use super::{SheetApp, theme};
use crate::fonts;

fn japanese_ui_scan_pending(windows: bool, prepared: bool, language: crate::i18n::Language, scan_done_before_setup: bool) -> bool {
    windows && !prepared && language == crate::i18n::Language::Ja && !scan_done_before_setup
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
        self.japanese_ui_font_scan_pending = false;
        self.fonts_han = Some(theme::HanOrder::of(self.ui.language));
        self.fonts_bound = self.used_fonts();
        self.fonts_seen = self.fonts_key();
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

    /// Installs the text-width closure once, on the first frame.
    pub(super) fn ensure_text_width(&mut self, ctx: &egui::Context) {
        if self.session.text_width.is_some() {
            return;
        }
        let ctx = ctx.clone();
        self.session.text_width = Some(std::sync::Arc::new(move |text, font, exact| theme::cell_text_width(&ctx, text, font, exact)));
    }

    /// Applies the font gates: a language Han-order change, startup/prepared fonts and workbook
    /// font binding. Every branch keeps its one-frame paint gate.
    pub(super) fn apply_font_state(&mut self, ctx: &egui::Context) {
        // A pending synthetic step owns the next real `ui` pass: `ui` returns at the font gate
        // before it handles input, so a font change requested now would consume the step without
        // applying it. Delay the change one frame; the hidden-paint request keeps it coming.
        let defer_font_change = self.synthetic_pending || !self.synthetic.is_empty();
        let retry_japanese_ui_fonts =
            !defer_font_change && self.japanese_ui_font_scan_pending && self.ui.language == crate::i18n::Language::Ja && fonts::scan_done();
        if retry_japanese_ui_fonts || (!defer_font_change && self.ui.language != crate::i18n::Language::Ja) {
            self.japanese_ui_font_scan_pending = false;
        }
        if !defer_font_change && self.fonts_han.is_some_and(|han| han != theme::HanOrder::of(self.ui.language)) {
            self.fonts_ready = false;
            self.fonts_set = false;
        }
        if retry_japanese_ui_fonts && !self.prepared_fonts {
            // Rebuild the UI and any workbook bindings together from the completed catalog.
            self.rebind_workbook_fonts(ctx, true);
        } else if !self.fonts_ready {
            self.start_font_setup(ctx);
        } else if self.fonts_rebind {
            // A font-set change made last frame is active now.
            self.fonts_rebind = false;
            self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        } else if !defer_font_change && !self.prepared_fonts && fonts::scan_done() {
            self.rebind_workbook_fonts(ctx, false);
        }
    }

    /// Applies the pending font set. New fonts apply from the next frame on: paint nothing until
    /// then. Startup always proceeds: without it a queued step would be re-offered forever.
    fn start_font_setup(&mut self, ctx: &egui::Context) {
        if self.fonts_set {
            self.fonts_ready = true;
            // The new set is active now: chart text was measured with the old one.
            self.chart_cache.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
            return;
        }
        // Capture before the regular/bold lookups. The catalog may complete while definitions are
        // being assembled, so sampling only after them can miss a face absent from one role.
        let japanese_ui_scan_pending = japanese_ui_scan_pending(cfg!(windows), self.prepared_fonts, self.ui.language, fonts::scan_done());
        if self.prepared_fonts {
            craft_ui::fonts::load(ctx, theme::pinned_font_definitions());
            theme::apply(ctx, self.ui.dark);
        } else {
            SheetApp::setup_context_for_language(ctx, self.ui.dark, self.ui.language);
        }
        self.fonts_set = true;
        // The rebuilt set has no workbook fonts yet: bind them again once it is active.
        self.fonts_bound.clear();
        self.fonts_seen = (0, 0);
        self.fonts_han = Some(theme::HanOrder::of(self.ui.language));
        self.japanese_ui_font_scan_pending = japanese_ui_scan_pending;
        ctx.request_repaint();
    }

    /// Binds the workbook's installed fonts once the background scan has finished. Adding fonts
    /// re-applies the font set, which egui activates at the next pass, so skip this frame's paint
    /// (same one-frame cost as startup). Only when an open workbook changed.
    fn rebind_workbook_fonts(&mut self, ctx: &egui::Context, force: bool) {
        let seen = self.fonts_key();
        if !force && seen == self.fonts_seen {
            return;
        }
        let used = self.used_fonts();
        self.fonts_seen = seen;
        if !force && used == self.fonts_bound {
            return;
        }
        craft_ui::fonts::load(ctx, theme::font_definitions_with(self.ui.language, &used));
        self.fonts_set = true;
        self.fonts_bound = used;
        self.fonts_rebind = true;
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalog_that_finishes_during_setup_keeps_the_japanese_retry_pending() {
        let pending = japanese_ui_scan_pending(true, false, crate::i18n::Language::Ja, false);
        let catalog_finished_during_setup = true;
        assert!(pending && catalog_finished_during_setup, "the pre-setup snapshot survives completion during role lookups");
        assert!(!japanese_ui_scan_pending(true, false, crate::i18n::Language::Ja, true), "a complete pre-setup catalog needs no retry");
        assert!(!japanese_ui_scan_pending(false, false, crate::i18n::Language::Ja, false), "non-Windows does not schedule this retry");
        assert!(!japanese_ui_scan_pending(true, true, crate::i18n::Language::Ja, false), "prepared test fonts do not schedule a host scan");
    }
}
