//! Data › From Web and a connection's properties: the windows over the web commands
//! (`gridcraft_engine::cmd::web`). From Web asks for an address, then shows what is there in its
//! Navigator, where Load imports the chosen table. Connection Properties holds how one connection
//! refreshes. All of them read `data.webConnections` on every frame and change nothing except
//! through those commands. The connections themselves are listed in a pane
//! ([`crate::connections_pane`]), which shares the parts here.
//!
//! A connection's whole address can hold a private key, so only its site is shown. The address a
//! person types into From Web is theirs to see.

use craft_behavior::{Selection, keyed};
use craft_ui::contract::{Bind, Props as _, SelectMode, Show as _, ShowCollection as _, Sizing};
use craft_ui::list::{List, ListRow};
use craft_ui::runtime::access::{Politeness, announce};
use egui::{Align, Layout, Sense, Stroke, TextWrapMode, UiBuilder};

use super::{Dialog, Json, Key, SheetApp, json, vec2};
use crate::controls::{Action, Caption, EditorUi as _};
use crate::i18n::Language;
use crate::theme::Tokens;

/// Columns of a table that the Navigator's preview shows.
const SHOWN_COLUMNS: usize = 6;
/// Minutes between refreshes when "Refresh every" is switched on.
const MINUTES: u32 = 60;
/// The least width of a button here, so a short word has room at its sides.
pub(crate) const BUTTON: f32 = 64.0;
/// The room a longer label keeps on each side of it.
const BESIDE_LABEL: f32 = 10.0;
/// The width the Navigator's list of tables takes beside the preview.
const LIST_WIDTH: f32 = 210.0;
/// The Navigator puts its list above the preview when it has less room than this.
const SIDE_BY_SIDE: f32 = 520.0;
/// The longest interval a connection keeps.
const MAX_MINUTES: u32 = gridcraft_engine::model::WebConnection::MAX_INTERVAL_MINUTES;

/// Why a look-up, a load, a refresh or Allow that arrived with synthetic control-channel input did
/// nothing: each fetches from a site or lets the workbook do so, which is the person's choice and
/// not an agent's.
pub(crate) const SYNTHETIC_WEB: &str = "Input from the control channel can't fetch from the web or allow a site: do this yourself.";

pub(crate) fn text<'a>(v: &'a Json, key: &str) -> &'a str {
    v.get(key).and_then(Json::as_str).unwrap_or_default()
}

pub(crate) fn flag(v: &Json, key: &str) -> bool {
    v.get(key).and_then(Json::as_bool).unwrap_or(false)
}

pub(crate) fn number(v: &Json, key: &str) -> u64 {
    v.get(key).and_then(Json::as_u64).unwrap_or(0)
}

fn on(d: &Dialog, key: &str) -> bool {
    d.values.get(key).and_then(Json::as_bool).unwrap_or(false)
}

fn value(d: &Dialog, key: &str) -> String {
    d.values.get(key).and_then(Json::as_str).unwrap_or_default().to_owned()
}

/// What the web commands report for the active workbook.
pub(crate) fn state(app: &mut SheetApp) -> Json {
    app.session.run("data.webConnections", json!({})).unwrap_or(Json::Null)
}

/// A site as it is shown: without the `https://` each of them starts with.
pub(crate) fn site_name(site: &str) -> &str {
    site.strip_prefix("https://").unwrap_or(site)
}

/// Sites as they are shown, in one line.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn site_names(sites: &[String]) -> String {
    sites.iter().map(|site| site_name(site)).collect::<Vec<_>>().join(", ")
}

/// Announces `status` when it is not what the dialog said last, so a change away from the
/// keyboard focus (busy, found, failed) is heard once.
fn say(ui: &egui::Ui, d: &mut Dialog, status: Option<(&str, Politeness)>) {
    let said = d.values.get("_announced").and_then(Json::as_str);
    match status {
        Some((text, politeness)) if said != Some(text) => {
            announce(ui.ctx(), text.to_owned(), politeness);
            d.values.insert("_announced".into(), json!(text));
        }
        None if said.is_some() => {
            d.values.remove("_announced");
        }
        _ => {}
    }
}

/// The mark before a problem: a disc with an exclamation mark, so colour is not its only sign.
fn warning_mark(ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 8.0, t.warning);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "!", crate::theme::ui_bold(11.0), t.on_warning);
}

/// A problem, in words, after its mark.
pub(crate) fn problem(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        warning_mark(ui);
        ui.add(Caption::new(text).wrap());
    });
}

/// Something under way, in words, after a spinner.
pub(crate) fn busy(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        craft_ui::display::Spinner::new().show(ui);
        ui.caption(text);
    });
}

/// A quiet line of explanation.
pub(crate) fn note(ui: &mut egui::Ui, text: &str) {
    let dim = Tokens::get(ui.ctx()).text_dim;
    ui.add(Caption::new(egui::RichText::new(text).color(dim)).wrap());
}

/// A button of these windows, at least [`BUTTON`] wide.
pub(crate) fn button(label: &str) -> Action {
    Action::new(label).min_size(vec2(BUTTON, 0.0))
}

/// A button with room on both sides of its label, however long that is, and never narrower than
/// [`button`].
pub(crate) fn roomy_button(ui: &egui::Ui, label: &str) -> Action {
    Action::new(label).min_size(vec2(roomy_width(ui, label), 0.0))
}

/// How wide [`roomy_button`] makes a button with this label.
pub(crate) fn roomy_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER).size().x;
    (text + 2.0 * BESIDE_LABEL).max(BUTTON)
}

/// The button a window's Enter key stands for.
fn default_button(label: &str) -> Action {
    Action::primary(label).min_size(vec2(BUTTON, 0.0))
}

/// Whether Enter was pressed anew in this frame, taking it. A key held down since an earlier step
/// is not a choice to take the next one.
fn enter_pressed(ui: &egui::Ui) -> bool {
    let fresh = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. })));
    !crate::controls::any_popup_open(ui.ctx()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) && fresh
}

/// One row of a [`pick_list`]: its name, a short mark at its end and what the mark stands for.
struct Row {
    name: String,
    mark: String,
    meaning: String,
}

/// A list to choose one of `rows` from, as one stop for the Tab key with the arrow keys moving
/// inside it; it shows `most` rows and scrolls to the others. Returns the row chosen and whether
/// it was activated (Enter or a double-click).
fn pick_list(ui: &mut egui::Ui, id: &str, label: &str, rows: &[Row], current: usize, most: u16) -> (usize, bool) {
    let index = current.min(rows.len().saturating_sub(1));
    let keys: Vec<usize> = (0..rows.len()).collect();
    let mut selected = Selection::single(index);
    let mut lead = Some(index);
    let list =
        List::new(label.to_owned()).id(ui.make_persistent_id(id)).listbox().select(SelectMode::Single).primary_picks(true).sizing(Sizing::FillWidth);
    // A list that fits is as high as its rows, with nothing to scroll.
    let list = if rows.len() > usize::from(most) { list.max_rows(most) } else { list.natural_height(true) };
    let list = list.selection(Bind::bound(&mut selected)).keyboard_lead(Bind::bound(&mut lead));
    let source = keyed(&keys, |&i| i);
    let out = ui
        .push_id(id, |ui| {
            list.show_items(ui, &source, &mut |i, _| match rows.get(*i) {
                Some(row) if !row.mark.is_empty() => ListRow::new(row.name.clone()).trailing_named(row.mark.clone(), row.meaning.clone()).option(),
                Some(row) => ListRow::new(row.name.clone()).option(),
                None => ListRow::new(String::new()).option(),
            })
        })
        .inner;
    let list = crate::controls::resolve_dialog_list(ui.ctx(), &selected, out, true);
    (list.chosen.or(list.keyboard_lead).unwrap_or(index), list.confirm)
}

/// Opens one of the dialogs here by its name.
pub(super) fn open(app: &mut SheetApp, name: &str, params: &Json) -> Dialog {
    match name {
        "fromWeb" => open_from_web(params),
        "webNavigator" => open_navigator(app, params),
        _ => open_properties(app, params),
    }
}

impl Dialog {
    /// Notes that the address of From Web was handed to it by an agent, not typed by the person:
    /// a click on OK looks it up, and Enter does not, until the person has put their own in its
    /// place.
    pub(crate) fn address_was_given(&mut self) {
        self.address_given |= matches!(self.name.as_str(), "fromWeb" | "webNavigator");
    }

    /// The step of From Web that was just opened takes over from this one: an address that was
    /// handed over stays one there.
    fn hand_on(&self, app: &mut SheetApp) {
        if self.address_given
            && let Some(step) = app.dialog.as_mut()
        {
            step.address_was_given();
        }
    }

    /// The control channel opened the dialog or set one of its values. What an agent hands to
    /// From Web that way is not the person's typing.
    pub(crate) fn filled_in_by_caller(&mut self) {
        if gridcraft_engine::file_access::current().is_some() {
            self.address_was_given();
        }
    }
}

/// The first step of Data › From Web: the dialog `data.fromWeb` asks for when it gets no address.
fn open_from_web(params: &Json) -> Dialog {
    Dialog::custom("fromWeb", "From Web", json!({"url": text(params, "url")}))
}

/// The second step: what was found at `url`, which the first step looked up. Load runs
/// `data.fromWeb` with what the dialog holds ([`import_params`]), as `ui.dialog.confirm` does.
fn open_navigator(app: &mut SheetApp, params: &Json) -> Dialog {
    let url = text(params, "url");
    let web = state(app);
    let page = web.get("preview").filter(|p| text(p, "url") == url).and_then(|p| p.get("found")).is_some_and(|f| text(f, "format") == "html");
    // A page is a choice among its tables; a file or a feed is one table to look at.
    let mut d = Dialog::custom("webNavigator", if page { "Navigator" } else { "From Web" }, json!({"url": url}));
    d.command = Some("data.fromWeb");
    d
}

/// The parameters the Navigator's Load runs `data.fromWeb` with: only what the dialog shows, so a
/// caller that opened it can't have the person import into a table they didn't choose.
pub(super) fn import_params(d: &Dialog) -> Json {
    let mut p = json!({"url": value(d, "url").trim()});
    for key in ["table", "occurrence"] {
        if let Some(v) = d.values.get(key).filter(|v| !v.is_null()) {
            p[key] = v.clone();
        }
    }
    p
}

/// Load was refused: the Navigator stays as it was and says why.
pub(super) fn import_failed(d: &mut Dialog, error: &str) {
    d.values.insert("importError".into(), json!(error));
    d.values.insert("importErrorNew".into(), json!(true));
}

/// Load went through: says what came in, or that it is being fetched.
pub(super) fn imported(app: &mut SheetApp, result: &Json) {
    let lang = app.ui.language;
    let said = match result.get("sheet").and_then(Json::as_str) {
        Some(sheet) => lang.tr_fill("Loaded into the new sheet {sheet}.", &[("sheet", sheet)]),
        None if result.get("fetching").is_some() => lang.tr("Fetching the data…").to_owned(),
        None => lang.tr("Loaded.").to_owned(),
    };
    app.toast = Some((said, crate::now_ms()));
}

/// The address as it is looked up: `https://` goes before one typed without a scheme, since
/// nothing else can be fetched.
fn full_address(typed: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains("://") { typed.to_owned() } else { format!("https://{typed}") }
}

/// Whether no pointer button is down, pressed or released in this frame: a press that begins
/// later begins on what was drawn before it.
pub(crate) fn pointer_at_rest(ctx: &egui::Context) -> bool {
    ctx.input(|i| !i.pointer.any_down() && !i.pointer.any_pressed() && !i.pointer.any_released())
}

/// What the keys and the clipboard put into a one-line field in this frame, as it lands there.
fn typed_in(ui: &egui::Ui) -> String {
    ui.input(|i| {
        let put = i.events.iter().filter_map(|event| match event {
            egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text)) => Some(text.clone()),
            egui::Event::Paste(text) => Some(text.replace(['\r', '\n'], " ")),
            _ => None,
        });
        put.collect()
    })
}

/// The text box `field` has nothing to undo from here on.
fn forget_undo(ctx: &egui::Context, field: egui::Id) {
    if let Some(mut edit) = egui::TextEdit::load_state(ctx, field) {
        edit.clear_undoer();
        edit.store(ctx, field);
    }
}

/// Data › From Web, first step: the address. OK looks it up, and the Navigator takes over once
/// something was found there; a failure is said here, with the address as it was typed.
pub(super) fn from_web(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    let web = state(app);
    if !flag(&web, "canFetch") {
        note(ui, lang.tr("Web data can't be fetched here. Use the GridCraft desktop app to import from the web."));
        let close = close_row(ui, lang, open);
        if !d.focus_initialized {
            d.focus_initialized = close.has_focus();
            close.request_focus();
        }
        return;
    }
    let looked = value(d, "lookedUp");
    let mut url = value(d, "url");
    // Another address can be looked up at once: that drops the look-up under way.
    let waiting = flag(&web, "previewing") && !looked.is_empty() && full_address(&url) == looked;

    let label = ui.caption(lang.tr("URL:"));
    // A plain text box, as Find and Go To have: what is typed is there at once for Enter.
    let field = ui.add(egui::TextEdit::singleline(&mut url).desired_width(ui.available_width()).id_salt("from_web_address")).labelled_by(label.id);
    // Asked for until it has landed: the window's first frame only measures.
    if !d.focus_initialized {
        // Undo reaches nothing that the field held when the dialog was open before.
        forget_undo(ui.ctx(), field.id);
        if field.has_focus() {
            d.focus_initialized = true;
        } else {
            field.request_focus();
        }
    }
    if field.changed() {
        d.values.insert("url".into(), json!(url));
        if app.synthetic_acting() {
            // Input from the control channel is not the person's typing.
            d.address_given = true;
        } else if d.address_given && (url.trim().is_empty() || url == typed_in(ui)) {
            // The address is the person's once nothing of what was handed over is left: the field
            // is empty, or holds only what they typed or pasted over all of it. Adding to it or
            // trimming it leaves it as it was. The field's undo starts over with their own text.
            d.address_given = false;
            forget_undo(ui.ctx(), field.id);
        }
    }
    // An address the person didn't type is theirs to read first: a click on OK looks it up.
    let given =
        lang.tr("This address was filled in for you. Check it, then click OK to look it up. Enter works once you clear it or replace all of it.");
    if d.address_given {
        note(ui, given);
    }
    // What OK looks up, and whether it was in front of the person before a press began.
    let address = full_address(&url);
    let seen = d.shown == address;
    if pointer_at_rest(ui.ctx()) {
        d.shown.clone_from(&address);
    }

    // What was found belongs to the address as it stands: a changed address is looked up again.
    let preview = web.get("preview").filter(|p| !looked.is_empty() && text(p, "url") == looked && url.trim() == looked);
    let found = preview.and_then(|p| p.get("found"));
    if found.and_then(|f| f.get("tables")).and_then(Json::as_array).is_some_and(|tables| !tables.is_empty()) {
        // The Navigator shows it from here on; it comes back to this step when asked to.
        app.open_dialog("webNavigator", json!({"url": looked}));
        d.hand_on(app);
        *open = false;
        return;
    }
    let failed = match preview.map(|p| text(p, "error")).filter(|e| !e.is_empty()) {
        Some(why) => lang.tr_fill("The address couldn't be read: {reason}.", &[("reason", &lang.tr_error(why))]),
        None if found.is_some() => lang.tr("Nothing to load was found at the address.").to_owned(),
        None => value(d, "error"),
    };
    let status = if waiting {
        let text = lang.tr("Looking up the address…");
        busy(ui, text);
        Some((text.to_owned(), Politeness::Polite))
    } else if !failed.is_empty() {
        problem(ui, &failed);
        Some((failed, Politeness::Assertive))
    } else {
        None
    };
    say(ui, d, status.as_ref().map(|(text, politeness)| (text.as_str(), *politeness)));

    ui.add_space(8.0);
    let (mut ok, mut pointed, mut cancel) = (false, false, false);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // OK is the button of the address it is drawn with: a press that began on another
            // address is not a click on this one.
            let press = ui.push_id(&address, |ui| ui.add_enabled(!waiting, default_button(lang.tr("OK")))).inner;
            (ok, pointed) = (press.clicked(), press.clicked_by(egui::PointerButton::Primary));
            cancel = ui.add(button(lang.tr("Cancel"))).clicked();
        });
    });
    // A button the keyboard pressed has the Enter key; otherwise Enter is OK.
    let enter = enter_pressed(ui);
    // An address that was handed over is looked up by a click of the pointer on OK only, and one
    // whose press began with this address drawn. A key, on OK too, says what to do instead.
    let keyed = d.address_given && !cancel && (enter || (ok && !pointed));
    let (ok, enter) = if d.address_given { (pointed && seen, false) } else { (ok, enter) };
    if keyed {
        announce(ui.ctx(), given.to_owned(), Politeness::Assertive);
    }
    if cancel {
        *open = false;
    } else if (ok || enter) && app.synthetic_acting() {
        d.values.insert("error".into(), json!(lang.tr(SYNTHETIC_WEB)));
    } else if ok || (enter && !waiting) {
        d.values.insert("url".into(), json!(address));
        d.values.remove("error");
        match app.run("data.webPreview", json!({"url": address})) {
            Ok(_) => {
                d.values.insert("lookedUp".into(), json!(address));
            }
            Err(e) => {
                d.values.remove("lookedUp");
                d.values.insert("error".into(), json!(lang.tr_error(&e)));
            }
        }
        ui.ctx().request_repaint();
    }
}

/// Data › From Web, second step: the tables found at the address beside a preview of the chosen
/// one, as they would come in. Load imports it; Back returns to the address.
pub(super) fn navigator(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    let web = state(app);
    let url = value(d, "url");
    let preview = web.get("preview").filter(|p| text(p, "url") == url);
    let found = preview.and_then(|p| p.get("found"));
    let tables = found.and_then(|f| f.get("tables")).and_then(Json::as_array).filter(|t| !t.is_empty());
    let page = found.is_some_and(|f| text(f, "format") == "html");
    // A page can hold more tables than a look-up lists: the count says them all, and a line says so.
    let more = found.map_or(0, |f| number(f, "more"));
    let listed = tables.filter(|_| more > 0).map(|tables| {
        let (shown, total) = (tables.len().to_string(), (tables.len() as u64 + more).to_string());
        lang.tr_fill("The first {shown} of {total} tables are listed.", &[("shown", &shown), ("total", &total)])
    });
    let status = tables.map(|tables| {
        let count = (tables.len() as u64 + more).to_string();
        let said = if page { lang.tr_fill("Tables found: {count}", &[("count", &count)]) } else { lang.tr("Data found.").to_owned() };
        listed.iter().fold(said, |said, listed| format!("{said} {listed}"))
    });
    say(ui, d, status.as_deref().map(|text| (text, Politeness::Polite)));

    if let Some(tables) = tables {
        let before = d.values.get("pick").and_then(Json::as_u64).and_then(|i| usize::try_from(i).ok()).unwrap_or(0).min(tables.len() - 1);
        let beside = page && ui.available_width() >= SIDE_BY_SIDE;
        // The list of the page's tables: the one chosen, and whether it was activated.
        let choose = |ui: &mut egui::Ui, most: u16| {
            let heading = lang.tr("Tables on the page:");
            ui.add(Caption::new(heading).wrap());
            let rows: Vec<Row> = tables
                .iter()
                .map(|t| {
                    let (rows, columns) = (number(t, "rowCount").to_string(), number(t, "columnCount").to_string());
                    // A name a page uses twice is told apart by its place.
                    let name = match number(t, "occurrence") {
                        0 => text(t, "name").to_owned(),
                        n => format!("{} ({})", text(t, "name"), n + 1),
                    };
                    Row {
                        name,
                        mark: format!("{rows} × {columns}"),
                        meaning: lang.tr_fill("Rows: {rows}, columns: {columns}", &[("rows", &rows), ("columns", &columns)]),
                    }
                })
                .collect();
            let chosen = pick_list(ui, "from_web_tables", heading, &rows, before, most);
            if let Some(listed) = &listed {
                note(ui, listed);
            }
            chosen
        };
        let (pick, activated) = if beside {
            ui.horizontal_top(|ui| {
                let chosen = ui
                    .vertical(|ui| {
                        ui.set_width(LIST_WIDTH);
                        choose(ui, 9)
                    })
                    .inner;
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    look(ui, lang, tables.get(chosen.0), page, 8);
                });
                chosen
            })
            .inner
        } else {
            let chosen = if page { choose(ui, 4) } else { (before, false) };
            if page {
                ui.add_space(4.0);
            }
            look(ui, lang, tables.get(chosen.0), page, 5);
            chosen
        };
        *confirm |= activated;
        if pick != before && app.synthetic_acting() {
            // Input from the control channel is not the person's choice.
            d.address_given = true;
        }
        d.values.insert("pick".into(), json!(pick));
        // The command takes a page's table by its name and place; other data has neither.
        match tables.get(pick).and_then(|table| Some((table.get("name").filter(|_| page)?, number(table, "occurrence")))) {
            Some((name, occurrence)) => {
                d.values.insert("table".into(), name.clone());
                d.values.insert("occurrence".into(), json!(occurrence));
            }
            None => {
                d.values.remove("table");
                d.values.remove("occurrence");
            }
        }
        ui.add_space(6.0);
        let mut said = vec![];
        if page {
            said.push(lang.tr("Tables from pages come in as text.").to_owned());
        }
        let site = preview.map(|p| site_name(text(p, "site"))).unwrap_or_default();
        said.push(lang.tr_fill("Loading lets this workbook fetch from {site} until it is closed.", &[("site", site)]));
        note(ui, &said.join(" "));
    } else {
        note(ui, lang.tr("What was found at the address is no longer at hand. Go back and look it up again."));
    }
    let failed = match value(d, "importError") {
        refused if refused.is_empty() => value(d, "error"),
        refused => lang.tr_error(&refused),
    };
    if !failed.is_empty() {
        ui.add_space(2.0);
        problem(ui, &failed);
        // The same text again after another try is said again.
        if d.values.remove("importErrorNew").is_some() {
            announce(ui.ctx(), failed, Politeness::Assertive);
        }
    }

    // What a caller put into the Navigator is the person's to read first: a click on Load loads it.
    let given = lang.tr("This was filled in for you. Check it, then click Load. To use the keyboard, go back and enter the address yourself.");
    if d.address_given {
        ui.add_space(2.0);
        note(ui, given);
    }

    let ready = tables.is_some();
    // What Load imports, and whether it was in front of the person before a press began.
    let choice = import_params(d).to_string();
    let seen = d.shown == choice;
    if pointer_at_rest(ui.ctx()) {
        d.shown.clone_from(&choice);
    }
    ui.add_space(8.0);
    let (mut back, mut load, mut pointed, mut cancel) = (false, false, false, false);
    ui.horizontal(|ui| {
        back = ui.add(button(lang.tr("Back")).tooltip(lang.tr("Back to the address"))).clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Load is the button of the choice it is drawn with: a press that began on another
            // table or address is not a click on this one.
            let button = ui.push_id(&choice, |ui| ui.add_enabled(ready, default_button(lang.tr("Load")))).inner;
            (load, pointed) = (button.clicked(), button.clicked_by(egui::PointerButton::Primary));
            cancel = ui.add(self::button(lang.tr("Cancel"))).clicked();
            // One table to look at: the keyboard starts on the button that loads it.
            if !d.focus_initialized && ready && !page {
                d.focus_initialized = button.has_focus();
                button.request_focus();
            }
        });
    });
    // A button the keyboard pressed has the Enter key; otherwise Enter is Load.
    let enter = enter_pressed(ui);
    let asked = load || enter || *confirm;
    *confirm = false;
    // What a caller put into the Navigator is loaded by a click of the pointer on Load only, and
    // one whose press began with it drawn. A key, on Load and in the list too, says what to do
    // instead.
    let acts = if d.address_given { load && pointed && seen } else { asked };
    if d.address_given && asked && !(load && pointed) && !cancel && !back {
        announce(ui.ctx(), given.to_owned(), Politeness::Assertive);
    }
    if cancel {
        *open = false;
    } else if back {
        app.open_dialog("fromWeb", json!({"url": url}));
        d.hand_on(app);
        *open = false;
    } else if acts && app.synthetic_acting() {
        d.values.remove("importError");
        d.values.insert("error".into(), json!(lang.tr(SYNTHETIC_WEB)));
    } else if acts && ready {
        for key in ["error", "importError"] {
            d.values.remove(key);
        }
        *confirm = true;
    }
}

/// The chosen table under its name and size: its first rows and columns, as they would come in.
fn look(ui: &mut egui::Ui, lang: Language, table: Option<&Json>, page: bool, most: usize) {
    let Some(table) = table else { return };
    let (rows, columns) = (number(table, "rowCount"), number(table, "columnCount"));
    let size = lang.tr_fill("Rows: {rows}, columns: {columns}", &[("rows", &rows.to_string()), ("columns", &columns.to_string())]);
    let heading = if page { format!("{} · {size}", text(table, "name")) } else { size };
    ui.add(Caption::new(heading).wrap());
    preview_table(ui, table, most);
    let shown = |shown: usize, total: u64, words: &str| {
        (total > shown as u64).then(|| lang.tr_fill(words, &[("shown", &shown.to_string()), ("total", &total.to_string())]))
    };
    let cut: Vec<String> = [
        shown(most, rows, "The first {shown} of {total} rows are shown."),
        shown(SHOWN_COLUMNS, columns, "The first {shown} of {total} columns are shown."),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !cut.is_empty() {
        note(ui, &cut.join(" "));
    }
}

/// The first `most` rows of a table that was found, and its first columns.
fn preview_table(ui: &mut egui::Ui, table: &Json, most: usize) {
    let t = Tokens::get(ui.ctx());
    let cells = |row: &Json| -> Vec<String> {
        // A column under a group has both names, one per line; shown on one.
        row.as_array()
            .map(|a| a.iter().take(SHOWN_COLUMNS).map(|c| c.as_str().unwrap_or_default().replace('\n', " › ")).collect())
            .unwrap_or_default()
    };
    let head = table.get("columns").map(cells).unwrap_or_default();
    let body: Vec<Vec<String>> = table.get("rows").and_then(Json::as_array).map(|r| r.iter().take(most).map(cells).collect()).unwrap_or_default();
    let columns = head.len().max(1);
    let (pad, height) = (6.0, 22.0);
    egui::Frame::NONE.stroke(Stroke::new(1.0, t.separator)).corner_radius(3.0).inner_margin(1.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let width = (ui.available_width() / columns as f32).floor();
        for (r, row) in std::iter::once(&head).chain(&body).enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(width * columns as f32, height), Sense::hover());
            // The heading row is set apart by its fill, its weight and the line under it.
            if r == 0 {
                ui.painter().rect_filled(rect, 0.0, t.header_bg);
                ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, t.separator));
            }
            for (c, cell) in row.iter().enumerate() {
                let at = egui::Rect::from_min_size(rect.min + vec2(c as f32 * width + pad, 0.0), vec2(width - 2.0 * pad, height));
                let ink = if r == 0 { t.header_text } else { t.text };
                let mut shown = egui::RichText::new(cell).color(ink);
                if r == 0 {
                    shown = shown.strong();
                }
                ui.scope_builder(UiBuilder::new().max_rect(at).layout(Layout::left_to_right(Align::Center)), |ui| {
                    ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                    ui.add(egui::Label::new(shown).selectable(false));
                });
            }
        }
    });
}

/// A row with the one button that closes the dialog; the response is the button's.
fn close_row(ui: &mut egui::Ui, lang: Language, open: &mut bool) -> egui::Response {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui.add(button(lang.tr("Close")));
            if close.clicked() {
                *open = false;
            }
            close
        })
        .inner
    })
    .inner
}

/// How long ago a connection's data came in, in words.
pub(crate) fn refreshed(lang: Language, seconds: u64) -> String {
    match seconds / 60 {
        0 => lang.tr("Refreshed less than a minute ago").to_owned(),
        minutes if minutes < 120 => lang.tr_fill("Refreshed {minutes} min ago", &[("minutes", &minutes.to_string())]),
        minutes => lang.tr_fill("Refreshed {hours} h ago", &[("hours", &(minutes / 60).to_string())]),
    }
}

/// The sites of the workbook's connections that it may not fetch from yet, each once.
pub(crate) fn sites_to_allow(web: &Json) -> Vec<String> {
    waiting_sites(web, |_| true)
}

/// Those of them that a connection wants to refresh from without being asked: when the file
/// opens, or by time. A connection refreshed by hand asks for nothing.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sites_asked_for(web: &Json) -> Vec<String> {
    waiting_sites(web, |c| flag(c, "refreshOnOpen") || number(c, "refreshEvery") > 0)
}

fn waiting_sites(web: &Json, counts: impl Fn(&Json) -> bool) -> Vec<String> {
    let mut sites: Vec<String> = web
        .get("connections")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter(|c| !flag(c, "allowed") && counts(c))
        .map(|c| text(c, "site").to_owned())
        .filter(|site| !site.is_empty())
        .collect();
    sites.sort_unstable();
    sites.dedup();
    sites
}

/// What a connection fills, in words.
pub(crate) fn fills(lang: Language, c: &Json) -> String {
    match (c.get("table").and_then(Json::as_str), c.get("sheet").and_then(Json::as_str)) {
        (Some(table), Some(sheet)) => {
            lang.tr_fill("{table} on sheet {sheet} ({range})", &[("table", table), ("sheet", sheet), ("range", text(c, "range"))])
        }
        _ => lang.tr("No table: the one it filled is gone").to_owned(),
    }
}

/// The connection named `name` as the web commands report it.
fn connection(web: &Json, name: &str) -> Option<Json> {
    web.get("connections")?.as_array()?.iter().find(|c| text(c, "name") == name).cloned()
}

/// The name of the connection that fills the table the active cell is in, for Properties asked for
/// without a connection (its key tip, the command search).
pub(crate) fn connection_at_selection(app: &mut SheetApp) -> Option<String> {
    let (sheet, cell) = {
        let d = app.session.active()?;
        (d.wb.active()?.name.clone(), d.selection.active)
    };
    let web = state(app);
    let inside = |c: &Json| text(c, "sheet") == sheet && gridcraft_engine::core::RangeRef::parse(text(c, "range")).is_some_and(|r| r.contains(cell));
    web.get("connections")?.as_array()?.iter().find(|c| inside(c)).map(|c| text(c, "name").to_owned())
}

/// Connection Properties for the connection `name`: how it refreshes. OK saves with
/// `data.connectionProperties` ([`properties_params`]). For a name the workbook has no connection
/// of, the dialog says so.
fn open_properties(app: &mut SheetApp, params: &Json) -> Dialog {
    let name = text(params, "name");
    let c = connection(&state(app), name).unwrap_or_default();
    let minutes = number(&c, "refreshEvery");
    let mut d = Dialog::custom(
        "connectionProperties",
        "Connection Properties",
        json!({
            "name": name,
            "every": minutes > 0,
            "minutes": if minutes > 0 { minutes } else { u64::from(MINUTES) },
            "refreshOnOpen": flag(&c, "refreshOnOpen"),
        }),
    );
    d.command = Some("data.connectionProperties");
    d
}

/// The parameters Connection Properties' OK runs `data.connectionProperties` with.
pub(super) fn properties_params(d: &Dialog) -> Json {
    json!({
        "name": value(d, "name"),
        "refreshEvery": if on(d, "every") { d.values.get("minutes").and_then(Json::as_u64).unwrap_or(0) } else { 0 },
        "refreshOnOpen": on(d, "refreshOnOpen"),
    })
}

/// Connection Properties: what the connection is, and under "Refresh control" whether it refreshes
/// by time and when the file opens. Neither allows its site: what that takes is said here.
pub(super) fn properties(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    let t = Tokens::get(ui.ctx());
    let Some(c) = connection(&state(app), &value(d, "name")) else {
        note(ui, lang.tr("This connection is not in the workbook any more."));
        close_row(ui, lang, open);
        return;
    };
    let site = c.get("site").and_then(Json::as_str).map(site_name);
    let table = fills(lang, &c);
    egui::Grid::new("web_connection").num_columns(2).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
        for (label, value) in [("Connection name:", text(&c, "title")), ("Site:", site.unwrap_or("–")), ("Fills:", table.as_str())] {
            ui.caption(egui::RichText::new(lang.tr(label)).color(t.text_dim));
            ui.caption(value);
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    ui.caption(egui::RichText::new(lang.tr("Refresh control")).font(crate::theme::ui_bold(13.0)));
    let mut every = on(d, "every");
    let mut minutes = d.values.get("minutes").and_then(Json::as_u64).and_then(|m| u32::try_from(m).ok()).unwrap_or(MINUTES);
    let changed = ui
        .horizontal(|ui| {
            let switched = ui.check(&mut every, lang.tr("Refresh every")).changed();
            let field = crate::controls::number::Number::new(&mut minutes).range(1..=MAX_MINUTES);
            let typed = ui.add_enabled(every, field).accessible_name(lang.tr("Minutes between refreshes")).changed();
            ui.caption(lang.tr("minutes"));
            switched || typed
        })
        .inner;
    if changed {
        d.values.insert("every".into(), json!(every));
        d.values.insert("minutes".into(), json!(minutes));
    }
    let mut on_open = on(d, "refreshOnOpen");
    if ui.check(&mut on_open, lang.tr("Refresh data when opening the file")).changed() {
        d.values.insert("refreshOnOpen".into(), json!(on_open));
    }
    if let Some(site) = site.filter(|_| !flag(&c, "allowed")) {
        ui.add_space(4.0);
        note(ui, &lang.tr_fill("{site} is not allowed yet. Nothing is fetched from it until you allow it.", &[("site", site)]));
    }
    super::show::ok_cancel_with_button_priority(ui, confirm, open);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_typed_without_a_scheme_is_looked_up_over_https_and_others_stay_as_typed() {
        assert_eq!(full_address(" example.com/rates "), "https://example.com/rates");
        assert_eq!(full_address("http://example.com"), "http://example.com");
        assert_eq!(full_address("  "), "");
    }

    #[test]
    fn load_sends_only_the_address_and_the_chosen_table() {
        let mut d = Dialog::custom("webNavigator", "Navigator", json!({"url": " https://example.com/rates ", "into": "Payroll", "refreshEvery": 5}));
        d.values.insert("table".into(), json!("rates"));
        d.values.insert("occurrence".into(), json!(1));
        d.values.insert("_announced".into(), json!("Tables found: 2"));
        assert_eq!(import_params(&d), json!({"url": "https://example.com/rates", "table": "rates", "occurrence": 1}));
    }
}
