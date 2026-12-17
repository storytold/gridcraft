//! Title bar (Quick Access Toolbar), ribbon tabs and ribbon groups, and keyboard shortcuts.

use egui::{Align2, Color32, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use gridcraft_engine::model::{HAlign, Style, VAlign};
use serde_json::json;

use crate::SheetApp;
use crate::icons::{self, Icon};
use crate::keytips::keytip_table;
use crate::theme::{self, Cat, Tokens};
use crate::widgets::{
    big_button, big_split_button, color_palette, icon_button, small_button, small_split_button, small_toggle_button, split_button, toggle_button,
};

mod automate;
mod contextual;
mod controls;
mod data;
mod developer;
mod formulas;
mod galleries;
mod home;
mod insert;
mod page_layout;
mod review;
mod shortcuts;
mod title_bar;
mod view;

use automate::automate;
use contextual::{chart_design, table_design};
pub(crate) use controls::{ComboResult, editable_combo};
use controls::{act, keytip, keytip_named};
use data::data;
use developer::developer;
use formulas::formulas;
pub use home::FONTS;
use home::home;
use insert::{draw, insert};
use page_layout::page_layout;
use review::review;
pub(crate) use shortcuts::quick_analysis;
pub use shortcuts::shortcut;
pub use title_bar::{MAC_CONTENT_LEFT, MAC_TITLE_BAR, TITLE_LEFT_PAD, title_bar, window_frame};
use title_bar::{TITLE_BAR_H, TITLE_CONTROL_H};
use view::view;

pub const TABS: &[&str] = &["Home", "Insert", "Draw", "Page Layout", "Formulas", "Data", "Review", "View", "Automate", "Developer"];
const _: () = assert!(TITLE_CONTROL_H < TITLE_BAR_H, "title-bar controls keep a margin above and below");

/// Draws the ribbon tabs and the active tab's horizontally scrollable card, resetting an unavailable contextual tab to Home.
pub fn show(app: &mut SheetApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let collapsed = app.ui.ribbon_collapsed;
    let h = if collapsed { 34.0 } else { 34.0 + 92.0 };
    // A contextual tab exists only while its object is selected (Excel hides Table Design once the
    // cell leaves the table); a remembered one that is gone would draw an empty ribbon.
    if CONTEXTUAL_TABS.contains(&app.ui.ribbon_tab.as_str()) && !contextual_tabs(app).contains(&app.ui.ribbon_tab.as_str()) {
        app.ui.ribbon_tab = "Home".to_string();
    }
    egui::Panel::top("ribbon")
        .exact_size(h)
        .frame(egui::Frame::NONE.fill(t.window).inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 6 }))
        .show(ui, |ui| {
            // Tabs row. Ten tabs and the File tab are wider than a narrow window, so the row
            // scrolls with the same arrows the card's groups use; no tab is left clipped.
            let tabs_rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 32.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(tabs_rect), |ui| {
                let mut tabs: Vec<&str> = TABS.to_vec();
                let ctx_tabs = contextual_tabs(app);
                tabs.extend(ctx_tabs.iter());
                // The File tab is drawn outside TABS; its letter must be discoverable too.
                let mut keytip_tabs: Vec<&str> = Vec::new();
                if app.chrome.file_tab {
                    keytip_tabs.push("File");
                }
                keytip_tabs.extend(TABS.iter().copied());
                keytip_tabs.extend(ctx_tabs.iter().copied());
                // An overflowed tab is clipped out of the row with its keytip. Last frame's
                // overflow tells us which layout the row is in before we draw it this frame.
                let overflowed = TabsOverflow::get(ui.ctx()).overflows();
                let mut area =
                    egui::ScrollArea::horizontal().id_salt("ribbon_tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                if let Some((frame, x)) = ui.ctx().data_mut(|d| d.remove_temp::<(u64, f32)>(TabsOverflow::scroll_target_id()))
                    && ui.ctx().cumulative_frame_nr().saturating_sub(frame) <= 1
                {
                    area = area.horizontal_scroll_offset(x);
                }
                let scroll = area.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.add_space(8.0);
                        if app.chrome.file_tab {
                            file_menu(app, ui);
                        }
                        for tab in &tabs {
                            let contextual = ctx_tabs.contains(tab);
                            let active = app.ui.ribbon_tab == *tab;
                            let font = theme::ui_font(13.5);
                            let label = app.ui.language.tr_tab(tab);
                            let tw = ui.painter().layout_no_wrap(label.to_string(), font.clone(), t.text).size().x;
                            let (r, resp) = ui.allocate_exact_size(vec2(tw + 22.0, 30.0), Sense::click());
                            if resp.hovered() && !active {
                                ui.painter().rect_filled(r.shrink2(vec2(2.0, 4.0)), 5.0, t.hover);
                            }
                            let color = if contextual {
                                t.accent
                            } else if active {
                                t.text
                            } else {
                                t.text_dim
                            };
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, label, if active { theme::ui_bold(13.5) } else { font }, color);
                            if active {
                                let ul = Rect::from_center_size(pos2(r.center().x, r.bottom() - 3.0), vec2(tw.clamp(20.0, 40.0), 3.0));
                                ui.painter().rect_filled(ul, 1.5, t.accent);
                            }
                            if resp.clicked() {
                                if active && !collapsed {
                                    app.ui.ribbon_collapsed = true;
                                } else {
                                    app.ui.ribbon_tab = tab.to_string();
                                    app.ui.ribbon_collapsed = false;
                                }
                            }
                            if resp.double_clicked() {
                                app.ui.ribbon_collapsed = !collapsed;
                            }
                            if !overflowed
                                && app.keytips.prefix() == Some("")
                                && let Some(sequence) = keytip_table::tab_sequence(tab)
                            {
                                keytip(app, ui, sequence, pos2(r.center().x, r.bottom() - 1.0));
                            }
                        }
                    });
                });
                let tab_row = scroll.inner_rect;
                scroll_arrows(ui, &t, ScrollRow::Tabs, scroll);
                // In a narrow window the row is scrolled, so a clipped tab's badge would be
                // clipped with it. Paint all the tab letters inside the visible row instead.
                if overflowed {
                    let badges = {
                        let painter = ui.painter();
                        let measure = |text: &str| painter.layout_no_wrap(text.to_string(), theme::ui_bold(10.5), t.text).size().x;
                        tab_keytip_badges(&keytip_tabs, tab_row, &app.ui.language, measure)
                    };
                    for (sequence, label, at) in badges {
                        keytip_named(app, ui, sequence, &label, at);
                    }
                }
            });
            if collapsed {
                return;
            }
            // Ribbon card. The row above it can be wider than a narrow window, so the card is kept
            // within the window (with the margin it has on the left), or its right scroll arrow
            // would be drawn off screen.
            let left = ui.cursor().min.x;
            let screen = ui.ctx().content_rect();
            let fits = (screen.right() - left - (left - screen.left()).max(0.0)).max(0.0);
            let card = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width().min(fits), 88.0));
            ui.painter().rect_filled(card, 10.0, t.ribbon);
            ui.painter().rect_stroke(card, 10.0, Stroke::new(1.0, t.ribbon_border), StrokeKind::Inside);
            let inner = card.shrink2(vec2(10.0, 6.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                // One scroll state per tab: a tab opened after scrolling another starts at its
                // left edge, and a tab keeps its own offset while others are used.
                let tab = app.ui.ribbon_tab.clone();
                let mut area = egui::ScrollArea::horizontal()
                    .id_salt(("ribbon_scroll", tab.as_str()))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                // egui 0.37 keeps `ScrollArea`'s offset private; `scroll_offset` is the supported
                // way to move it. An arrow click records the requested offset for the next frame.
                // Expire it if this tab stops rendering, rather than replaying it much later.
                if let Some((frame, x)) = ui.ctx().data_mut(|d| d.remove_temp::<(u64, f32)>(RibbonOverflow::scroll_target_id(tab.as_str())))
                    && ui.ctx().cumulative_frame_nr().saturating_sub(frame) <= 1
                {
                    area = area.horizontal_scroll_offset(x);
                }
                let scroll = area.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                        match app.ui.ribbon_tab.as_str() {
                            "Home" => home(app, ui),
                            "Insert" => insert(app, ui),
                            "Draw" => draw(app, ui),
                            "Page Layout" => page_layout(app, ui),
                            "Formulas" => formulas(app, ui),
                            "Data" => data(app, ui),
                            "Review" => review(app, ui),
                            "View" => view(app, ui),
                            "Developer" => developer(app, ui),
                            "Automate" => automate(app, ui),
                            "Table Design" => table_design(app, ui),
                            "Chart Design" => chart_design(app, ui),
                            crate::paper_view::TAB => crate::paper_view::ribbon_tab(app, ui),
                            _ => home(app, ui),
                        }
                    });
                });
                scroll_arrows(ui, &t, ScrollRow::Groups(tab.as_str()), scroll);
            });
        });
}

/// How much of the active tab's groups the ribbon card shows, recorded each frame for the scroll
/// arrows and for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RibbonOverflow {
    /// Width of all the tab's groups.
    pub content: f32,
    /// Width of the card's content area.
    pub visible: f32,
    /// How far the groups are scrolled.
    pub offset: f32,
    /// Height of the tallest group (a column of small buttons) and of the content area.
    pub content_height: f32,
    pub visible_height: f32,
}

impl RibbonOverflow {
    /// Returns the stable id for the ribbon overflow state.
    fn id() -> egui::Id {
        egui::Id::unique("ribbon_overflow")
    }

    /// Where an arrow click asks the next frame's `ScrollArea` to scroll to.
    fn scroll_target_id(tab: &str) -> egui::Id {
        egui::Id::unique(("ribbon_scroll_target", tab))
    }

    /// Last frame's overflow.
    pub fn get(ctx: &egui::Context) -> RibbonOverflow {
        ctx.data(|d| d.get_temp(Self::id())).unwrap_or_default()
    }

    /// Whether the groups are wider than the card.
    pub fn overflows(&self) -> bool {
        self.content > self.visible + 0.5
    }
}

/// How much of the tab row the window shows, recorded each frame for the tab row's scroll arrows
/// and for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabsOverflow {
    /// Width of File and every tab.
    pub content: f32,
    /// Width of the row's visible area.
    pub visible: f32,
    /// How far the row is scrolled.
    pub offset: f32,
}

impl TabsOverflow {
    fn id() -> egui::Id {
        egui::Id::unique("ribbon_tabs_overflow")
    }

    /// Where an arrow click asks the next frame's `ScrollArea` to scroll to.
    fn scroll_target_id() -> egui::Id {
        egui::Id::unique("ribbon_tabs_scroll_target")
    }

    /// Last frame's overflow.
    pub fn get(ctx: &egui::Context) -> TabsOverflow {
        ctx.data(|d| d.get_temp(Self::id())).unwrap_or_default()
    }

    /// Whether the row is wider than the window.
    pub fn overflows(&self) -> bool {
        self.content > self.visible + 0.5
    }
}

/// Which row's scroll arrows are drawn: the active tab's groups, or the ribbon's tab row.
#[derive(Clone, Copy)]
enum ScrollRow<'a> {
    Groups(&'a str),
    Tabs,
}

impl ScrollRow<'_> {
    /// The names the row's arrows answer to, left then right.
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            ScrollRow::Groups(_) => ("Scroll ribbon left", "Scroll ribbon right"),
            ScrollRow::Tabs => ("Scroll tabs left", "Scroll tabs right"),
        }
    }

    /// Distinguishes the two rows' arrow widgets: both are drawn in child scopes of the ribbon
    /// panel, which share a scope id, so the row's own tag keeps the ids apart.
    fn tag(self) -> &'static str {
        match self {
            ScrollRow::Groups(_) => "groups",
            ScrollRow::Tabs => "tabs",
        }
    }

    /// Where the arrow click asks the next frame's `ScrollArea` to scroll to.
    fn scroll_target_id(self) -> egui::Id {
        match self {
            ScrollRow::Groups(tab) => RibbonOverflow::scroll_target_id(tab),
            ScrollRow::Tabs => TabsOverflow::scroll_target_id(),
        }
    }
}

/// When a row is wider than its window, arrows at its edges scroll it (horizontal wheel or
/// trackpad input over it still does too).
fn scroll_arrows(ui: &mut Ui, t: &Tokens, row: ScrollRow<'_>, scroll: egui::scroll_area::ScrollAreaOutput<()>) {
    let inner = scroll.inner_rect;
    let max = (scroll.content_size.x - inner.width()).max(0.0);
    let offset = scroll.state.clamped_offset().x;
    let content = scroll.content_size.x;
    let overflows = content > inner.width() + 0.5;
    match row {
        ScrollRow::Groups(_) => {
            let overflow =
                RibbonOverflow { content, visible: inner.width(), offset, content_height: scroll.content_size.y, visible_height: inner.height() };
            ui.ctx().data_mut(|d| d.insert_temp(RibbonOverflow::id(), overflow));
        }
        ScrollRow::Tabs => {
            let overflow = TabsOverflow { content, visible: inner.width(), offset };
            ui.ctx().data_mut(|d| d.insert_temp(TabsOverflow::id(), overflow));
        }
    }
    if !overflows {
        return;
    }
    let (left_name, right_name) = row.labels();
    let step = (inner.width() * 0.6).max(60.0);
    let mut target = None;
    for (left, show) in [(true, offset > 0.5), (false, offset < max - 0.5)] {
        if !show {
            continue;
        }
        let r = if left {
            Rect::from_min_size(inner.left_top(), vec2(18.0, inner.height()))
        } else {
            Rect::from_min_size(pos2(inner.right() - 18.0, inner.top()), vec2(18.0, inner.height()))
        };
        let resp = ui.interact(r, ui.scope_id().with(("ribbon_scroll_arrow", row.tag(), left)), Sense::click());
        ui.painter().rect_filled(r, 4.0, if resp.hovered() { t.hover } else { t.ribbon });
        ui.painter().rect_stroke(r, 4.0, Stroke::new(1.0, t.ribbon_border), StrokeKind::Inside);
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), if left { Icon::Left } else { Icon::Right }, t.text);
        // The accessible name is the same translated string the tooltip shows: a screen reader
        // hears the language the interface is in, not the English source.
        let name = crate::i18n::current(ui.ctx()).tr(if left { left_name } else { right_name });
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if resp.on_hover_text(name).clicked() {
            target = Some(if left { offset - step } else { offset + step });
        }
    }
    if let Some(x) = target {
        let frame = ui.ctx().cumulative_frame_nr();
        ui.ctx().data_mut(|d| d.insert_temp(row.scroll_target_id(), (frame, x.clamp(0.0, max))));
        ui.ctx().request_repaint();
    }
}

/// The File tab opens the Backstage view (New, Open, Info, Save As, Print, Export, Options…), like
/// Excel's; the ribbon's tab and collapsed state are left as they were for when it closes.
fn file_menu(app: &mut SheetApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let label = egui::RichText::new(app.ui.language.tr("File")).font(theme::ui_font(13.5)).color(t.accent);
    let file = ui.add(egui::Button::new(label).frame(false).min_size(vec2(46.0, 30.0)));
    if file.clicked() {
        app.open_backstage(crate::backstage::Page::Home);
    }
    // In overflow mode the File keytip is painted by the tab_keytip_badges legend, so
    // painting it here too would draw two overlapping File badges.
    if !TabsOverflow::get(ui.ctx()).overflows()
        && app.keytips.prefix() == Some("")
        && let Some(sequence) = keytip_table::tab_sequence("File")
    {
        keytip(app, ui, sequence, pos2(file.rect.center().x, file.rect.bottom() - 1.0));
    }
}

/// System / Light / Dark, as in the View tab's Display theme box (`view.theme`).
fn theme_choices(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    let mode = app.ui.theme_mode();
    for (value, label) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
        if ui.radio(mode == value, lang.tr(label)).clicked() {
            act(app, "view.theme", json!({"mode": value}));
            ui.close();
        }
    }
}

const CONTEXTUAL_TABS: [&str; 3] = ["Table Design", "Chart Design", crate::paper_view::TAB];

fn contextual_tabs(app: &SheetApp) -> Vec<&'static str> {
    let mut v = Vec::new();
    if let Some(d) = app.session.active()
        && let Some(sh) = d.wb.active()
    {
        if sh.table_at(d.selection.active).is_some() {
            v.push("Table Design");
        }
        if app.selected_chart().is_some_and(|id| sh.charts.iter().any(|c| c.id == id)) {
            v.push("Chart Design");
        }
        if app.grid.hf_edit.is_some() {
            v.push(crate::paper_view::TAB);
        }
    }
    v
}
/// Badge centres for a scrolled tab row: one per tab with a keytip, in tab order, inside the row's
/// visible area. A tab clipped out of the row keeps its letter discoverable this way; `measure`
/// gives the rendered width of a badge's text so the next badge is laid out after its full box.
pub(crate) fn tab_keytip_badges(
    tabs: &[&str],
    visible: Rect,
    tr: &crate::i18n::Language,
    measure: impl Fn(&str) -> f32,
) -> Vec<(&'static str, String, egui::Pos2)> {
    let mut out = Vec::new();
    let mut x = visible.left() + 4.0;
    for tab in tabs {
        if let Some(sequence) = keytip_table::tab_sequence(tab) {
            let label = tr.tr_tab(tab).to_string();
            // `keytip_named` paints "<sequence> <label>" (rest plus the label) in a box with 7 px
            // of horizontal padding; leave a 2 px gap before the next badge.
            let width = measure(&format!("{sequence} {label}")) + 7.0;
            out.push((sequence, label, pos2(x + width / 2.0, visible.bottom() - 1.0)));
            x += width + 2.0;
        }
    }
    out
}

#[cfg(test)]
mod tooltip_tests {
    /// The #3563 follow-up: in a 600 px window the tab row scrolls, so the badges for tabs
    /// clipped out of it have to be laid out inside the visible row to stay discoverable.
    #[test]
    fn overflowed_tabs_keep_their_keytips_in_the_visible_row() {
        use super::{TABS, tab_keytip_badges};
        let visible = egui::Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(580.0, 32.0));
        let tabs: Vec<&str> = std::iter::once("File").chain(TABS.iter().copied()).collect();
        let measure = |text: &str| text.chars().count() as f32 * 6.0;
        let badges = tab_keytip_badges(&tabs, visible, &crate::i18n::Language::En, measure);
        let with_sequence = tabs.iter().filter(|tab| super::keytip_table::tab_sequence(tab).is_some()).count();
        assert_eq!(badges.len(), with_sequence, "every tab with a keytip has a badge");
        let sequences: Vec<_> = badges.iter().map(|(sequence, _, _)| *sequence).collect();
        assert!(sequences.contains(&"F") && sequences.contains(&"H"), "File and Home stay discoverable: {sequences:?}");
        let labels: Vec<_> = badges.iter().map(|(_, label, _)| label.as_str()).collect();
        assert!(labels.contains(&"File") && labels.contains(&"Home"), "badges name their translated tab: {labels:?}");
        assert!(
            badges.iter().all(|(sequence, label, _)| !label.starts_with(&format!("{sequence} "))),
            "the sequence is not repeated in the label: {badges:?}"
        );
        // Every badge box (measured text plus 7 px padding) is inside the visible row and none
        // overlaps the next.
        let mut right = visible.left();
        for (sequence, label, at) in &badges {
            let width = measure(&format!("{sequence} {label}")) + 7.0;
            let rect = egui::Rect::from_center_size(*at, egui::vec2(width, 1.0));
            assert!(rect.left() >= right, "badge {sequence} {label} overlaps the previous one: {rect:?} before {right}");
            assert!(
                visible.contains(*at) && rect.left() >= visible.left() && rect.right() <= visible.right(),
                "{sequence} {label}'s badge at {at:?} is outside the visible row"
            );
            right = rect.right();
        }
    }
    /// A ribbon tooltip names its control only; `widgets::tooltip_shortcut` adds the shortcut of
    /// the platform it runs on. A Command-key glyph written into the text would show on Windows
    /// and Linux, where the shortcut is a Ctrl or Alt one (AutoSum is Alt+=).
    #[test]
    fn tooltips_leave_the_shortcut_to_the_platform_lookup() {
        let sources = [
            include_str!("ribbon.rs"),
            include_str!("ribbon/automate.rs"),
            include_str!("ribbon/contextual.rs"),
            include_str!("ribbon/controls.rs"),
            include_str!("ribbon/data.rs"),
            include_str!("ribbon/formulas.rs"),
            include_str!("ribbon/galleries.rs"),
            include_str!("ribbon/home.rs"),
            include_str!("ribbon/insert.rs"),
            include_str!("ribbon/page_layout.rs"),
            include_str!("ribbon/review.rs"),
            include_str!("ribbon/shortcuts.rs"),
            include_str!("ribbon/title_bar.rs"),
            include_str!("ribbon/view.rs"),
        ];
        let mac_only = sources.iter().flat_map(|s| s.lines()).filter(|l| l.contains('\u{2318}')).collect::<Vec<_>>();
        assert!(mac_only.is_empty(), "Command-key glyph in ribbon text: {mac_only:?}");
    }
}
