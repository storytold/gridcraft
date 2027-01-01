//! The Queries & Connections pane: the workbook's web connections beside the sheet, each with its
//! state and what can be done with it (Refresh, Properties, Delete) as buttons and in its context
//! menu. It reads `data.webConnections` on every frame and changes nothing except through the web
//! commands. A site is allowed only by its own Allow button here, which is named after it.

use std::collections::HashMap;

use craft_ui::contract::Show as _;
use craft_ui::runtime::access::{Politeness, announce};
use egui::{Key, Modifiers, Sense, Stroke, Ui, UiBuilder, vec2};
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::controls::{Action, Caption};
use crate::dialogs::web::{
    BUTTON, SYNTHETIC_WEB, fills, flag, note, number, refreshed, roomy_button, roomy_width, site_name, sites_to_allow, state, text,
};
use crate::i18n::Language;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

/// The pane's title, and that of the messages it shows.
pub(crate) const TITLE: &str = "Queries & Connections";

/// Where the keyboard focus goes in the pane: when it has just opened, and when what had the
/// focus went away (Allow once pressed, a deleted connection).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Land {
    /// The first connection, or From Web while there is none.
    Start,
    /// The connection at this place in the list, or the last one when the list is shorter.
    Connection(usize),
}

/// What a connection's buttons and its context menu do.
#[derive(Clone, Copy)]
enum Do {
    Refresh,
    Properties,
    Delete,
}

/// The state of a connection in words, and the mark that goes before it.
enum Mark {
    Busy,
    Problem,
    Locked,
    Fine,
}

fn status(lang: Language, c: &Json) -> (Mark, String) {
    let (error, problem) = (text(c, "error"), text(c, "problem"));
    if flag(c, "refreshing") {
        (Mark::Busy, lang.tr("Refreshing…").to_owned())
    } else if !c.get("site").is_some_and(Json::is_string) {
        (Mark::Problem, lang.tr("Its address can't be fetched: only https addresses without a password are.").to_owned())
    } else if !problem.is_empty() {
        // What keeps it from refreshing whether or not its site is allowed.
        (Mark::Problem, lang.tr_error(problem))
    } else if !flag(c, "allowed") {
        (Mark::Locked, lang.tr("Not allowed yet").to_owned())
    } else if !error.is_empty() {
        (Mark::Problem, lang.tr_fill("The last refresh failed. {reason}", &[("reason", &lang.tr_error(error))]))
    } else {
        match c.get("refreshedSecondsAgo").and_then(Json::as_f64) {
            Some(seconds) => (Mark::Fine, refreshed(lang, seconds.max(0.0) as u64)),
            None => (Mark::Fine, lang.tr("Not refreshed since the workbook was opened").to_owned()),
        }
    }
}

/// What is said when a connection's state changes away from the keyboard focus: a refresh that
/// starts, ends or fails. The time since the last refresh is not news.
fn spoken(lang: Language, c: &Json) -> (String, Politeness) {
    match status(lang, c) {
        (Mark::Fine, _) if c.get("refreshedSecondsAgo").is_some_and(Json::is_number) => (lang.tr("Data updated").to_owned(), Politeness::Polite),
        (Mark::Problem, said) => (said, Politeness::Assertive),
        (_, said) => (said, Politeness::Polite),
    }
}

/// How a connection refreshes by itself, in words; nothing when it only refreshes by hand.
fn by_itself(lang: Language, c: &Json) -> Option<String> {
    let minutes = number(c, "refreshEvery");
    let every = (minutes > 0).then(|| lang.tr_fill("every {minutes} min", &[("minutes", &minutes.to_string())]));
    let on_open = flag(c, "refreshOnOpen").then(|| lang.tr("when the file opens").to_owned());
    let when: Vec<String> = every.into_iter().chain(on_open).collect();
    (!when.is_empty()).then(|| lang.tr_fill("Refreshes {when}", &[("when", &when.join(", "))]))
}

/// The mark, then the words, wrapped in the room that is left.
fn marked(ui: &mut Ui, mark: &Mark, said: &str) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal_top(|ui| {
        match mark {
            Mark::Busy => {
                craft_ui::display::Spinner::new().show(ui);
            }
            Mark::Problem => {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 8.0, t.warning);
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "!", crate::theme::ui_bold(11.0), t.on_warning);
            }
            Mark::Locked | Mark::Fine => {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                icons::paint(ui.painter(), r, if matches!(mark, Mark::Locked) { Icon::Lock } else { Icon::Check }, t.text_dim);
            }
        }
        ui.add(Caption::new(said).wrap());
    });
}

/// Draws the pane's content.
pub(crate) fn show(app: &mut SheetApp, ui: &mut Ui) {
    let lang = crate::i18n::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let web = state(app);
    let can_fetch = flag(&web, "canFetch");
    let list: Vec<Json> = web.get("connections").and_then(Json::as_array).cloned().unwrap_or_default();
    let land = app.grid.pane_land.take();
    // Every control of the pane that can hold the keyboard focus: Escape gives it back to the sheet.
    let mut stops: Vec<egui::Id> = vec![];

    if !can_fetch {
        note(ui, lang.tr("Web data can't be fetched here. Use the GridCraft desktop app to refresh these connections."));
        ui.add_space(4.0);
    }

    // Each site the workbook may not fetch from yet has a row of its own, with an Allow named
    // after it. The button is that site's: a press counts for the site it began on and for no
    // other, whatever joins or leaves the list before the release.
    let sites = if can_fetch { sites_to_allow(&web) } else { vec![] };
    let mut allow: Option<String> = None;
    if !sites.is_empty() {
        egui::Frame::NONE
            .fill(t.notice_warn_bg)
            .stroke(Stroke::new(1.0, t.notice_warn_border))
            .corner_radius(3.0)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    icons::paint(ui.painter(), r, Icon::Lock, t.notice_warn_border);
                    let said = lang.tr("Not allowed yet. Allowing a site lets this workbook fetch from it until it is closed.");
                    ui.add(Caption::new(egui::RichText::new(said).color(t.text)).wrap());
                });
                for site in &sites {
                    ui.add_space(2.0);
                    let shown = site_name(site);
                    ui.push_id(site, |ui| {
                        let label = lang.tr("Allow");
                        let mut button = |ui: &mut Ui| {
                            // Never wider than the pane has room for.
                            let width = roomy_width(ui, label).min(ui.available_width());
                            let press = ui.add(Action::new(label).min_size(vec2(width, 0.0)));
                            let name = lang.tr_fill("Allow {site}", &[("site", shown)]);
                            press.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                            stops.push(press.id);
                            if press.clicked() {
                                allow = Some(site.clone());
                            }
                        };
                        // The site's name has the room the button leaves, on as many lines as it
                        // needs. In a pane too narrow for both, the button goes under the name.
                        let room = ui.available_width() - roomy_width(ui, label) - ui.spacing().item_spacing.x;
                        if room >= BUTTON {
                            ui.horizontal(|ui| {
                                let line = vec2(room, ui.spacing().interact_size.y);
                                ui.allocate_ui_with_layout(line, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.set_width(room);
                                    ui.add(Caption::new(egui::RichText::new(shown).color(t.text)).wrap());
                                });
                                button(ui);
                            });
                        } else {
                            ui.add(Caption::new(egui::RichText::new(shown).color(t.text)).wrap());
                            button(ui);
                        }
                    });
                }
            });
        ui.add_space(6.0);
    }
    // The pane starts at its first connection: Allow is pressed by someone who went to it. It
    // opens at its top, with what waits to be allowed in view; later the focus is followed.
    let follow = land.is_some_and(|land| land != Land::Start);
    let land = land.map(|land| match land {
        Land::Start => 0,
        Land::Connection(i) => i.min(list.len().saturating_sub(1)),
    });

    let heading = lang.tr("Connections");
    let shown = ui.add(Caption::new(egui::RichText::new(heading).font(crate::theme::ui_bold(13.0))));
    shown.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, heading));
    ui.add_space(2.0);
    let mut act: Option<(usize, Do)> = None;
    let mut from_web = false;
    if list.is_empty() {
        note(ui, lang.tr("This workbook has no web connections. From Web imports a table and adds one."));
        ui.add_space(4.0);
        let import = ui.add_enabled(can_fetch, Action::new(lang.tr("From Web…")));
        if land.is_some() {
            import.request_focus();
        }
        stops.push(import.id);
        from_web = import.clicked();
    }
    for (i, c) in list.iter().enumerate() {
        let title = text(c, "title");
        let (mark, said) = status(lang, c);
        let fills_a_table = c.get("table").is_some_and(Json::is_string) && text(c, "problem").is_empty();
        let can_refresh = can_fetch && flag(c, "allowed") && fills_a_table && !flag(c, "refreshing");
        let mut pressed: Option<Do> = None;
        let mut inside: Vec<egui::Id> = vec![];
        let mut on_button = false;
        // The card is one stop for the Tab key, named after its connection and state; its buttons
        // follow. A right-click anywhere on it, or the menu key while it has the focus, opens its menu.
        let card = ui
            .scope_builder(UiBuilder::new().id_salt(("web_connection", text(c, "name"))).sense(Sense::click()), |ui| {
                let focused = ui.response().has_focus();
                let edge = if focused { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, t.separator) };
                egui::Frame::NONE.fill(t.menu_bg).corner_radius(6.0).inner_margin(8.0).stroke(edge).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(Caption::new(egui::RichText::new(title).font(crate::theme::ui_bold(13.0))).wrap());
                    marked(ui, &mark, &said);
                    let site = c.get("site").and_then(Json::as_str).map(site_name).unwrap_or("–");
                    let dim = |text: String| egui::RichText::new(text).color(t.text_dim);
                    ui.add(Caption::new(dim(format!("{} {site}", lang.tr("Site:")))).wrap());
                    ui.add(Caption::new(dim(format!("{} {}", lang.tr("Fills:"), fills(lang, c)))).wrap());
                    if let Some(when) = by_itself(lang, c) {
                        ui.add(Caption::new(dim(when)).wrap());
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (label, what, enabled, tip) in [
                            ("Refresh", Do::Refresh, can_refresh, "Fetches the data again"),
                            ("Properties…", Do::Properties, true, "How this connection refreshes"),
                            ("Delete", Do::Delete, true, "Deletes the connection. The table keeps its data."),
                        ] {
                            let label = lang.tr(label);
                            let press = ui.add_enabled(enabled, roomy_button(ui, label).tooltip(lang.tr(tip)));
                            // The same three buttons are on every card: each is named with its connection.
                            let name = format!("{label}: {title}");
                            press.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &name));
                            inside.push(press.id);
                            on_button |= press.contains_pointer();
                            if press.clicked() {
                                pressed = Some(what);
                            }
                        }
                    });
                });
            })
            .response;
        let name = format!("{title}, {said}");
        card.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, &name));
        if land == Some(i) {
            card.request_focus();
            if follow {
                card.scroll_to_me(None);
            }
        }
        // Enter on the card, or a double-click on it, opens its Properties. A key held down since
        // something else was done is not that choice.
        let entered = card.has_focus()
            && ui.input_mut(|input| {
                let fresh = input.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }));
                fresh && input.consume_key(Modifiers::NONE, Key::Enter)
            });
        // The pointer anywhere on the card but on its buttons is on the connection, its words
        // included: a click there gives it the keyboard, a double-click opens its Properties and
        // a right-click its menu.
        let on_card = !on_button && ui.rect_contains_pointer(card.rect);
        let (clicked, double, secondary) = ui.input(|input| {
            let pointer = &input.pointer;
            (pointer.primary_clicked(), pointer.button_double_clicked(egui::PointerButton::Primary), pointer.secondary_clicked())
        });
        let (clicked, double, secondary) = (on_card && clicked, on_card && double, on_card && secondary);
        if clicked {
            card.request_focus();
        }
        if entered || card.double_clicked() || double {
            pressed = Some(Do::Properties);
        }
        inside.push(card.id);
        let here = ui.memory(|m| m.focused()).is_some_and(|f| inside.contains(&f));
        let keyed = here && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Menu) || input.consume_key(Modifiers::SHIFT, Key::F10));
        // A menu the keyboard opened hangs from the card and takes the focus; the pointer's opens where it is.
        let by_key = card.id.with("menu_by_key");
        let command = if keyed || secondary || card.secondary_clicked() {
            ui.data_mut(|d| d.insert_temp(by_key, (keyed, keyed)));
            Some(egui::SetOpenCommand::Bool(true))
        } else {
            (clicked || card.clicked()).then_some(egui::SetOpenCommand::Bool(false))
        };
        let (hangs, mut wants_focus) = ui.data(|d| d.get_temp::<(bool, bool)>(by_key)).unwrap_or_default();
        let menu = egui::Popup::menu(&card).open_memory(command);
        let menu = if hangs { menu } else { menu.at_pointer_fixed() };
        let shown = menu.show(|ui| {
            ui.set_min_width(180.0);
            for (n, (label, what, enabled)) in
                [("Refresh", Do::Refresh, can_refresh), ("Properties…", Do::Properties, true), ("Delete", Do::Delete, true)].into_iter().enumerate()
            {
                let item = ui.add_enabled(enabled, Action::new(lang.tr(label)).frame(false).min_size(vec2(164.0, 0.0)));
                if wants_focus && !ui.is_sizing_pass() && (enabled || n > 0) {
                    item.request_focus();
                    wants_focus = false;
                }
                if item.clicked() {
                    pressed = Some(what);
                    ui.close();
                }
            }
        });
        if shown.is_some() {
            ui.data_mut(|d| d.insert_temp(by_key, (hangs, wants_focus)));
        } else if hangs && ui.data_mut(|d| d.remove_temp::<(bool, bool)>(by_key)).is_some() && pressed.is_none() {
            // Closed without a choice: the focus goes back to the card the menu hung from.
            card.request_focus();
        }
        stops.extend(inside);
        if let Some(what) = pressed {
            act = Some((i, what));
        }
        ui.add_space(6.0);
    }
    say_changes(app, ui, lang, &list);

    if let Some(site) = allow {
        match app.allow_web_connections(std::slice::from_ref(&site)) {
            Ok(allowed) => {
                let said = lang.tr_fill("Allowed: {sites}", &[("sites", &allowed.join(", "))]);
                announce(ui.ctx(), said.clone(), Politeness::Polite);
                app.toast = Some((said, crate::now_ms()));
                // Its Allow is gone once it was pressed: the focus it had goes to the first
                // connection that can be refreshed now, not to the next site's Allow.
                let first = list.iter().position(|c| text(c, "site") == site).unwrap_or(0);
                app.grid.pane_land = Some(Land::Connection(first));
            }
            Err(e) => app.message = Some((TITLE.into(), e)),
        }
    } else if from_web {
        app.run_or_alert("data.fromWeb", json!({}));
    } else if let Some((i, what)) = act
        && let Some(c) = list.get(i)
    {
        let name = text(c, "name");
        match what {
            // A refresh fetches: input from the control channel can't start one.
            Do::Refresh if app.synthetic_acting() => app.message = Some((TITLE.into(), SYNTHETIC_WEB.into())),
            Do::Refresh => {
                if let Err(e) = app.run("data.refreshConnection", json!({"name": name})) {
                    app.message = Some((TITLE.into(), crate::clean_error(&e)));
                }
            }
            Do::Properties => app.open_dialog("connectionProperties", json!({"name": name})),
            Do::Delete => match app.run("data.deleteConnection", json!({"name": name})) {
                Ok(_) => {
                    let said = lang.tr_fill("Deleted the connection {name}. Its table keeps the data.", &[("name", text(c, "title"))]);
                    announce(ui.ctx(), said.clone(), Politeness::Polite);
                    app.toast = Some((said, crate::now_ms()));
                    // Its card is gone: the focus goes to the one that took its place.
                    app.grid.pane_land = Some(Land::Connection(i));
                }
                Err(e) => app.message = Some((TITLE.into(), crate::clean_error(&e))),
            },
        }
    }

    // Escape leaves the pane for the sheet, which stays as it is.
    if let Some(focused) = ui.memory(|m| m.focused()).filter(|f| stops.contains(f))
        && !crate::controls::any_popup_open(ui.ctx())
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
    {
        ui.memory_mut(|m| m.surrender_focus(focused));
    }
    // "Refreshed 3 min ago" moves on while nothing else happens.
    if !list.is_empty() {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(20));
    }
}

/// Announces each connection whose state changed since the pane last drew it: a refresh starts
/// and ends away from the keyboard focus. What the pane opens with is not a change.
fn say_changes(app: &SheetApp, ui: &Ui, lang: Language, list: &[Json]) {
    let key = egui::Id::unique(("gridcraft.web_connections.said", app.ui_window(), app.session.active().map(|d| d.uid)));
    let before = ui.data(|d| d.get_temp::<HashMap<String, String>>(key));
    let mut now = HashMap::new();
    for c in list {
        let (said, politeness) = spoken(lang, c);
        if let Some(before) = &before
            && before.get(text(c, "name")).is_some_and(|earlier| *earlier != said)
        {
            announce(ui.ctx(), format!("{}: {said}", text(c, "title")), politeness);
        }
        now.insert(text(c, "name").to_owned(), said);
    }
    ui.data_mut(|d| d.insert_temp(key, now));
}
