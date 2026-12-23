//! The item list of a PivotTable field: the menu under the buttons a report shows beside its
//! report filters and on its row and column field headers. It picks which items the field shows,
//! with a search box, and applies them with `pivot.filter`.
//!
//! Keyboard: Alt+Down on the cell opens it with the search box focused. Down and Up walk the list
//! (Page Down/Up, Home and End jump), Space ticks, Tab goes on to the buttons, Enter is OK and Esc
//! closes without changes.

use egui::{EventFilter, Id, Key, Modifiers, Pos2, Ui, vec2};
use gridcraft_engine::model::{PivotButton, PivotTable, SheetViewMode};
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::grid::editor::popup_dismissed;
use crate::i18n::Language;

const WIDTH: f32 = 260.0;
const LIST_HEIGHT: f32 = 240.0;
/// Rows Page Down and Page Up move by.
const PAGE: usize = 10;

struct Item {
    label: String,
    /// The label as the search compares it.
    key: String,
    /// The filter shows it now.
    shown: bool,
    checked: bool,
}

/// An open item list and its ticks, not applied yet.
pub struct PivotFilterMenu {
    button: PivotButton,
    /// The report the items were read from. A command can change, delete or replace it while the
    /// list is open; the list closes then, as its ticks are about the old one.
    report: PivotTable,
    field: String,
    at: Pos2,
    items: Vec<Item>,
    search: String,
    /// The items the list shows, as positions in `items`: all of them, or those the search finds.
    listed: Vec<usize>,
    /// While searching: the ticks of the listed items, all on at first. The ticks from before the
    /// search stay in `items`.
    found: Vec<bool>,
    /// While searching: OK adds the found items to the ones ticked before instead of replacing them.
    add: bool,
    /// The list row the keyboard is moving to.
    go_to: Option<usize>,
    /// The rows drawn last, the scroll offset and the height they were drawn with.
    rows: Vec<(Id, usize)>,
    offset: f32,
    height: f32,
    search_id: Option<Id>,
    /// Buttons that keep Enter as their click.
    buttons: Vec<Id>,
    drawn: bool,
}

impl PivotFilterMenu {
    /// The cell whose button opened it.
    pub fn cell(&self) -> gridcraft_engine::core::CellRef {
        self.button.cell
    }

    fn load(app: &mut SheetApp, button: PivotButton, field: String, at: Pos2) -> Result<Self, String> {
        let answer = app.session.run("pivot.fieldItems", json!({"pivot": button.pivot, "field": field})).map_err(|e| crate::clean_error(&e))?;
        let report = report(app, button.pivot).cloned().ok_or_else(|| "There's no such PivotTable.".to_string())?;
        let items: Vec<Item> = answer["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                let label = i["label"].as_str().unwrap_or_default().to_string();
                let shown = i["shown"].as_bool().unwrap_or(true);
                Item { key: label.to_lowercase(), label, shown, checked: shown }
            })
            .collect();
        Ok(Self {
            button,
            report,
            field,
            at,
            listed: (0..items.len()).collect(),
            items,
            search: String::new(),
            found: Vec::new(),
            add: false,
            go_to: None,
            rows: Vec::new(),
            offset: 0.0,
            height: 0.0,
            search_id: None,
            buttons: Vec::new(),
            drawn: false,
        })
    }

    fn searching(&self) -> bool {
        !self.search.trim().is_empty()
    }

    /// Lists what the search finds, every match ticked.
    fn find(&mut self) {
        let needle = self.search.trim().to_lowercase();
        self.listed = self.items.iter().enumerate().filter(|(_, i)| i.key.contains(&needle)).map(|(n, _)| n).collect();
        self.found = if needle.is_empty() { Vec::new() } else { vec![true; self.listed.len()] };
        self.go_to = None;
        self.offset = 0.0;
    }

    fn ticked(&self, row: usize) -> bool {
        if self.searching() {
            self.found.get(row).copied().unwrap_or(false)
        } else {
            self.listed.get(row).and_then(|n| self.items.get(*n)).is_some_and(|i| i.checked)
        }
    }

    fn tick(&mut self, row: usize, on: bool) {
        if self.searching() {
            if let Some(t) = self.found.get_mut(row) {
                *t = on;
            }
        } else if let Some(i) = self.listed.get(row).and_then(|n| self.items.get_mut(*n)) {
            i.checked = on;
        }
    }

    fn any_ticked(&self) -> bool {
        (0..self.listed.len()).any(|r| self.ticked(r))
    }

    fn all_ticked(&self) -> bool {
        (0..self.listed.len()).all(|r| self.ticked(r))
    }

    /// Which items OK shows, in the order of `items`.
    fn choice(&self) -> Vec<bool> {
        if !self.searching() {
            return self.items.iter().map(|i| i.checked).collect();
        }
        let mut on: Vec<bool> = self.items.iter().map(|i| self.add && i.checked).collect();
        for (n, _) in self.listed.iter().zip(&self.found).filter(|(_, ticked)| **ticked) {
            if let Some(o) = on.get_mut(*n) {
                *o = true;
            }
        }
        on
    }

    fn apply(&self, app: &mut SheetApp) {
        let choice = self.choice();
        if choice.iter().zip(&self.items).all(|(on, i)| *on == i.shown) {
            return;
        }
        let selected = if choice.iter().all(|on| *on) {
            Json::Null
        } else {
            self.items.iter().zip(&choice).filter(|(_, on)| **on).map(|(i, _)| i.label.as_str()).collect()
        };
        app.run_or_alert("pivot.filter", json!({"pivot": self.button.pivot, "field": self.field, "selected": selected}));
        self.reveal(app);
    }

    /// Scrolls back to the report when the filter left it shorter, with all of it above the rows in
    /// view: the frozen rows would stay over empty ones.
    fn reveal(&self, app: &mut SheetApp) {
        let scroll = app.view().scroll;
        let Some(sh) = app.session.active().and_then(|d| d.wb.active()) else { return };
        let Some(report) = report(app, self.button.pivot).and_then(|p| p.last_range) else { return };
        // Page Layout view scrolls over pages, not rows.
        if sh.view != SheetViewMode::Normal {
            return;
        }
        let frozen = sh.freeze.map_or(0, |(rows, _)| rows);
        let origin = sh.row_top(frozen);
        // A hair past the edge so a row that starts exactly at the scroll offset is the one found.
        let first = sh.row_at(origin + f64::from(scroll.y.max(0.0)) + 0.01);
        if report.end.row < frozen || report.end.row >= first {
            return;
        }
        let y = (sh.row_top(report.start.row.max(frozen)) - origin) as f32;
        if let Some(view) = app.view_mut() {
            view.scroll.y = y;
        }
    }

    /// Takes the keys that walk the list while the search box or a list row has the focus.
    fn walk(&mut self, ui: &Ui) {
        let Some(focused) = ui.ctx().memory(|m| m.focused()) else { return };
        let row = self.rows.iter().find(|(id, _)| *id == focused).map(|(_, r)| *r);
        let in_search = self.search_id == Some(focused);
        let Some(last) = self.listed.len().checked_sub(1).filter(|_| row.is_some() || in_search) else { return };
        let pressed = |key: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if pressed(Key::ArrowDown) {
            self.go_to = Some(row.map_or(0, |r| (r + 1).min(last)));
        } else if pressed(Key::PageDown) {
            self.go_to = Some((row.unwrap_or(0) + PAGE).min(last));
        } else if let Some(row) = row {
            if pressed(Key::ArrowUp) {
                self.go_to = row.checked_sub(1);
                if row == 0
                    && let Some(id) = self.search_id
                {
                    ui.memory_mut(|m| m.request_focus(id));
                }
            } else if pressed(Key::PageUp) {
                self.go_to = Some(row.saturating_sub(PAGE));
            } else if pressed(Key::Home) {
                self.go_to = Some(0);
            } else if pressed(Key::End) {
                self.go_to = Some(last);
            }
        }
    }

    /// The search box, the All box and the list.
    fn choices(&mut self, ui: &mut Ui, lang: Language) {
        let hint = lang.tr("Search");
        let field = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(hint).desired_width(f32::INFINITY)).accessible_name(hint);
        self.search_id = Some(field.id);
        if !self.drawn {
            field.request_focus();
        }
        if field.changed() {
            self.find();
        }
        let searching = self.searching();
        let mut all = self.all_ticked();
        let some = !all && self.any_ticked();
        let label = lang.tr(if searching { "(All Search Results)" } else { "(All)" });
        if self.listed.is_empty() {
            ui.label(lang.tr("No matches"));
        } else if ui.add(egui::Checkbox::new(&mut all, label).indeterminate(some)).changed() {
            for row in 0..self.listed.len() {
                self.tick(row, all);
            }
        }
        self.list(ui, lang);
        if searching && self.items.iter().any(|i| !i.checked) {
            ui.checkbox(&mut self.add, lang.tr("Add to the current filter"));
        }
    }

    /// The items. Only the rows in view are laid out, so thousands of them cost nothing.
    fn list(&mut self, ui: &mut Ui, lang: Language) {
        let row_height = ui.spacing().interact_size.y;
        let step = row_height + ui.spacing().item_spacing.y;
        let mut area = egui::ScrollArea::vertical().id_salt("pivot_filter_items").max_height(LIST_HEIGHT).auto_shrink([false, true]);
        if let Some(row) = self.go_to {
            let top = row as f32 * step;
            let height = if self.height > 0.0 { self.height } else { LIST_HEIGHT };
            area = area.vertical_scroll_offset(self.offset.clamp((top + row_height - height).max(0.0), top));
        } else if self.offset == 0.0 {
            // A new search starts at the top.
            area = area.vertical_scroll_offset(0.0);
        }
        let mut rows = Vec::new();
        let out = area.show_rows(ui, row_height, self.listed.len(), |ui, range| {
            // One line per item: a long name is cut, and shown whole on hover.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for row in range {
                let Some(label) = self.listed.get(row).and_then(|n| self.items.get(*n)).map(|i| i.label.clone()) else { continue };
                let text = if label == "(blank)" { lang.tr("(blank)") } else { label.as_str() };
                let mut on = self.ticked(row);
                let r = ui.add(egui::Checkbox::new(&mut on, text)).on_hover_text(text);
                if r.changed() {
                    self.tick(row, on);
                }
                if self.go_to == Some(row) {
                    r.request_focus();
                    self.go_to = None;
                }
                if r.has_focus() {
                    // Down and Up move by row, not to the nearest widget on screen.
                    ui.memory_mut(|m| m.set_focus_lock_filter(r.id, EventFilter { vertical_arrows: true, ..Default::default() }));
                }
                rows.push((r.id, row));
            }
        });
        self.rows = rows;
        self.offset = out.state.clamped_offset().y;
        self.height = out.inner_rect.height();
    }
}

/// The report with id `pivot` on the active sheet.
fn report(app: &SheetApp, pivot: u32) -> Option<&PivotTable> {
    app.session.active()?.wb.active()?.pivots.iter().find(|p| p.id == pivot)
}

/// Opens the item list of a report's field button at `at`.
pub(crate) fn open(app: &mut SheetApp, button: PivotButton, at: Pos2) {
    let Some(field) = button.fields.first().cloned() else { return };
    match PivotFilterMenu::load(app, button, field, at) {
        Ok(menu) => app.grid.pivot_filter = Some(menu),
        Err(e) => app.message = Some(("PivotTable".into(), e)),
    }
}

/// Draws the open item list; OK applies it, and Cancel, Esc or a click elsewhere close it.
pub(crate) fn show(app: &mut SheetApp, ui: &Ui) {
    let Some(mut menu) = app.grid.pivot_filter.take() else { return };
    if report(app, menu.button.pivot) != Some(&menu.report) {
        return;
    }
    let lang = crate::i18n::current(ui.ctx());
    // Enter is OK from the search box and the list; a focused button keeps it as its click.
    let on_button = ui.ctx().memory(|m| m.focused()).is_some_and(|f| menu.buttons.contains(&f));
    let enter = !on_button && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    menu.walk(ui);
    let (mut close, mut other_field) = (false, None);
    let area = egui::Area::new(Id::unique("pivot_filter_menu")).fixed_pos(menu.at + vec2(-180.0, 10.0)).order(egui::Order::Foreground);
    let response = area.show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_width(WIDTH);
            if menu.button.fields.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    for f in &menu.button.fields {
                        if ui.selectable_label(*f == menu.field, f).clicked() && *f != menu.field {
                            other_field = Some(f.clone());
                        }
                    }
                });
            } else {
                ui.label(egui::RichText::new(&menu.field).strong());
            }
            menu.choices(ui, lang);
            ui.separator();
            ui.horizontal(|ui| {
                // A report with no item ticked would be empty.
                let any = menu.choice().contains(&true);
                let ok = ui.add_enabled(any, egui::Button::new(lang.tr("OK")));
                let cancel = ui.button(lang.tr("Cancel"));
                menu.buttons = vec![ok.id, cancel.id];
                if ok.clicked() || (enter && any) {
                    menu.apply(app);
                    close = true;
                }
                close |= cancel.clicked();
            });
        });
    });
    if close || popup_dismissed(&response.response, menu.drawn) {
        return;
    }
    menu.drawn = true;
    match other_field {
        Some(field) => match PivotFilterMenu::load(app, menu.button, field, menu.at) {
            Ok(next) => app.grid.pivot_filter = Some(next),
            Err(e) => app.message = Some(("PivotTable".into(), e)),
        },
        None => app.grid.pivot_filter = Some(menu),
    }
}
