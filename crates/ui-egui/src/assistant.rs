//! AI Assistant: a chat pane that edits the open workbook while the person keeps working.
//!
//! The conversation runs on a background thread that talks to the Claude API (Messages API over
//! HTTPS). The model never touches the workbook directly: each tool call it makes becomes a
//! [`ControlRequest`], the same request an MCP agent sends, which the window runs between frames
//! through [`crate::control::handle`]. So the assistant can do exactly what the automation
//! interface can do, every change goes through the command registry and the undo stack, and the
//! person can type, scroll and edit while the model is thinking.
//!
//! File commands run confined to the agent folders (File › Options › Agents), as they do for an
//! MCP agent; with none set, nothing can be opened or saved by the assistant.
//!
//! It signs in with the browser through the Claude CLI (`ant auth login`, a Claude Console
//! account), or with an API key: `ANTHROPIC_API_KEY`, or one entered in the pane and kept in
//! `assistant.key` in the settings folder (readable by its owner only). See [`auth`].

mod attach;
mod auth;
mod markdown;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use egui::Ui;
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::control::{ControlRequest, Outcome};
use crate::theme::{self, Tokens};
use auth::{Credential, Login};

/// The pane's id in `GridState::pane`.
pub const PANE: &str = "assistant";

/// Default model; the pane lets the person pick another one.
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

const KEY_FILE: &str = "assistant.key";
const MODEL_FILE: &str = "assistant.model";
const EFFORT_FILE: &str = "assistant.effort";

/// The models the picker offers: id and name.
const MODELS: &[(&str, &str)] =
    &[("claude-opus-5-5", "Opus 5.5"), ("claude-sonnet-5-5", "Sonnet 5.5"), ("claude-haiku-5-5", "Haiku 5.5"), ("claude-fable-5-2", "Fable 5.2")];
/// How hard the model thinks: quicker and cheaper at the start, more thorough at the end.
const EFFORTS: &[(&str, &str)] = &[("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];
const DEFAULT_EFFORT: &str = "medium";

/// Commands the assistant may not run: they change who may control the window or close it.
const REFUSED_COMMANDS: &[&str] = &["options.agents", "app.quit", "ui.window.close", "ui.window.minimize", "ui.window.beginResize"];

/// One line of the visible conversation.
#[derive(Clone, Debug)]
pub enum Entry {
    /// Files the person attached to their next message.
    Files(Vec<String>),
    User(String),
    Assistant(String),
    /// A command the assistant ran: a short label and whether it worked.
    Action {
        label: String,
        ok: bool,
    },
    Notice(String),
}

/// What the worker thread reports to the window.
enum Event {
    Text(String),
    Action {
        label: String,
        ok: bool,
    },
    /// The turn ended; the conversation as the API must see it next time.
    Finished {
        history: Vec<Json>,
        error: Option<String>,
    },
}

/// A turn in progress.
struct Job {
    requests: Receiver<ControlRequest>,
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Assistant {
    pub transcript: Vec<Entry>,
    /// The conversation in API form (user, assistant and tool-result messages).
    history: Vec<Json>,
    pub draft: String,
    key_draft: String,
    pub model: String,
    settings_dir: Option<PathBuf>,
    job: Option<Job>,
    /// Scroll the transcript to its end at the next paint.
    stick_to_bottom: bool,
    /// The API key saved from the pane, read once.
    saved_key: Option<String>,
    /// The Claude CLI when it has a usable browser sign-in.
    profile: Option<PathBuf>,
    /// Whether the sign-in was looked for since the pane opened or a sign-in ended.
    checked: bool,
    check: Option<Receiver<Option<PathBuf>>>,
    login: Option<Receiver<Login>>,
    login_url: Option<String>,
    /// Why the last sign-in or key change didn't work.
    auth_error: Option<String>,
    pub effort: String,
    /// The message field's height at the last paint, so the conversation takes the rest.
    composer_height: f32,
    /// Files attached to the next message.
    pending: Vec<attach::Attachment>,
    /// Where the pane was at the last paint: files dropped there are attached.
    drop_rect: Option<egui::Rect>,
}

impl Assistant {
    /// Where the key and model choice are kept (the app's settings folder).
    pub fn set_settings_dir(&mut self, dir: Option<PathBuf>) {
        self.settings_dir = dir;
        if let Some(m) = self.read_setting(MODEL_FILE) {
            self.model = m;
        }
        self.saved_key = self.read_setting(KEY_FILE);
        if let Some(e) = self.read_setting(EFFORT_FILE) {
            self.effort = e;
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn model(&self) -> String {
        if self.model.trim().is_empty() { DEFAULT_MODEL.to_string() } else { self.model.trim().to_string() }
    }

    fn read_setting(&self, name: &str) -> Option<String> {
        let path = self.settings_dir.as_ref()?.join(name);
        let s = std::fs::read_to_string(path).ok()?;
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    /// What requests authenticate with, in [`auth`]'s order.
    fn credential(&self) -> Option<Credential> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        env("ANTHROPIC_API_KEY")
            .map(Credential::Key)
            .or_else(|| env("ANTHROPIC_AUTH_TOKEN").map(Credential::Token))
            .or_else(|| self.saved_key.clone().map(Credential::Key))
            .or_else(|| self.profile.clone().map(Credential::Profile))
    }

    fn save_key(&mut self, key: &str) -> Result<(), String> {
        let dir = self.settings_dir.clone().ok_or("There is no settings folder to keep the key in; set ANTHROPIC_API_KEY instead.")?;
        write_private(&dir.join(KEY_FILE), key.trim()).map_err(|e| format!("Couldn't save the key: {e}"))?;
        self.saved_key = Some(key.trim().to_string());
        Ok(())
    }

    fn forget_key(&mut self) {
        if let Some(dir) = &self.settings_dir {
            let _ = std::fs::remove_file(dir.join(KEY_FILE));
        }
        self.saved_key = None;
        self.checked = false;
    }

    /// Looks for the CLI's sign-in off the UI thread, once until something changes.
    fn check_sign_in(&mut self) {
        if !self.checked && self.check.is_none() && self.login.is_none() {
            self.checked = true;
            self.check = Some(auth::check());
        }
    }

    /// Takes in the sign-in check and the browser sign-in's progress.
    fn poll_auth(&mut self) {
        if let Some(rx) = &self.check
            && let Ok(found) = rx.try_recv()
        {
            self.profile = found;
            self.check = None;
        }
        let mut done = None;
        if let Some(rx) = &self.login {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    Login::Url(url) => {
                        if self.login_url.is_none() {
                            self.auth_error = auth::open_in_browser(&url).err();
                        }
                        self.login_url = Some(url);
                    }
                    Login::Done(r) => done = Some(r),
                }
            }
        }
        if let Some(r) = done {
            self.login = None;
            self.login_url = None;
            self.auth_error = r.err();
            self.checked = false;
            self.check_sign_in();
        }
    }

    fn start_login(&mut self, ctx: &egui::Context) {
        self.auth_error = None;
        match auth::find_ant() {
            Some(ant) => self.login = Some(auth::login(&ant, ctx)),
            None => self.auth_error = Some("The Claude CLI (ant) isn't installed.".into()),
        }
    }

    /// Whether the assistant can answer now: signed in, or with an API key.
    fn ready(&self) -> bool {
        self.credential().is_some()
    }

    fn effort(&self) -> String {
        if EFFORTS.iter().any(|(id, _)| *id == self.effort) { self.effort.clone() } else { DEFAULT_EFFORT.to_string() }
    }

    /// Keeps the model and effort chosen in the picker.
    fn save_choices(&self) {
        if let Some(dir) = &self.settings_dir {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(MODEL_FILE), self.model());
            let _ = std::fs::write(dir.join(EFFORT_FILE), self.effort());
        }
    }

    /// Shows the person's message, and the files that go with it, in the conversation.
    fn push_message(&mut self, text: &str, files: Vec<String>) {
        if !files.is_empty() {
            self.transcript.push(Entry::Files(files));
        }
        if !text.is_empty() {
            self.transcript.push(Entry::User(text.to_string()));
        }
    }

    /// Attaches files to the next message; a file that can't be attached says why.
    pub fn attach_paths(&mut self, paths: &[String]) {
        for p in paths {
            match attach::load(std::path::Path::new(p)) {
                Ok(a) => self.pending.push(a),
                Err(e) => self.transcript.push(Entry::Notice(e)),
            }
        }
        self.stick_to_bottom = true;
    }

    /// Starts a turn with the person's message.
    pub fn send(&mut self, ctx: &egui::Context, text: String) {
        let text = text.trim().to_string();
        if (text.is_empty() && self.pending.is_empty()) || self.busy() {
            return;
        }
        let Some(credential) = self.credential() else {
            self.transcript.push(Entry::Notice("Sign in first.".into()));
            return;
        };
        let files = std::mem::take(&mut self.pending);
        let attachments: Vec<Json> = files.iter().map(attach::Attachment::block).collect();
        let names: Vec<String> = files.into_iter().map(|f| f.name).collect();
        let (req_tx, req_rx) = std::sync::mpsc::channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let window = Window { requests: req_tx, events: ev_tx, ctx: ctx.clone() };
        self.push_message(&text, names);
        push_user_content(&mut self.history, &text, attachments);
        let started =
            spawn(Worker { credential, model: self.model(), effort: self.effort(), history: self.history.clone(), window, stop: stop.clone() });
        self.stick_to_bottom = true;
        match started {
            Ok(()) => self.job = Some(Job { requests: req_rx, events: ev_rx, stop }),
            Err(e) => self.transcript.push(Entry::Notice(e)),
        }
    }

    pub fn stop(&mut self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::SeqCst);
        }
    }

    pub fn clear(&mut self) {
        if self.busy() {
            return;
        }
        self.transcript.clear();
        self.history.clear();
    }
}

/// Runs the assistant's pending tool calls and takes in what its thread reported. Called once per
/// frame from the app's logic pass, like `control::poll`.
pub fn poll(app: &mut SheetApp, ctx: &egui::Context) {
    app.assistant.poll_auth();
    let Some(job) = app.assistant.job.take() else { return };
    while let Ok(req) = job.requests.try_recv() {
        if !req.take() {
            continue;
        }
        let reply = run_request(app, ctx, &req.method, &req.params);
        let _ = req.reply.send(reply);
    }
    let mut finished = false;
    while let Ok(ev) = job.events.try_recv() {
        match ev {
            Event::Text(t) => app.assistant.transcript.push(Entry::Assistant(t)),
            Event::Action { label, ok } => app.assistant.transcript.push(Entry::Action { label, ok }),
            Event::Finished { history, error } => {
                app.assistant.history = history;
                if let Some(e) = error {
                    app.assistant.transcript.push(Entry::Notice(e));
                }
                finished = true;
            }
        }
        app.assistant.stick_to_bottom = true;
    }
    if !finished {
        app.assistant.job = Some(job);
    }
}

/// One tool call from the model, run like an agent's request: file commands confined to the
/// agent folders, the agent settings and window closing refused.
fn run_request(app: &mut SheetApp, ctx: &egui::Context, method: &str, params: &Json) -> Json {
    if method == "engine.execute"
        && let Some(id) = params.get("command").and_then(Json::as_str)
        && REFUSED_COMMANDS.contains(&id)
    {
        return json!({"ok": false, "error": format!("The assistant may not run `{id}`.")});
    }
    if !matches!(method, "engine.execute" | "engine.commands" | "document.inspect" | "sheet.read" | "cell.get" | "selection.stats" | "window.list") {
        return json!({"ok": false, "error": format!("unknown method `{method}`")});
    }
    let roots = agent_roots(app);
    let outcome = gridcraft_engine::file_access::confine(Some(&roots), || crate::control::handle(app, ctx, method, params));
    match outcome {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => json!({"ok": false, "error": "screenshots are not available to the assistant"}),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn agent_roots(app: &SheetApp) -> Arc<gridcraft_engine::file_access::AutomationRoots> {
    app.agents.as_ref().map(|a| a.roots().clone()).unwrap_or_else(gridcraft_engine::file_access::AutomationRoots::none)
}

#[cfg(target_arch = "wasm32")]
fn agent_roots(_app: &SheetApp) -> Arc<gridcraft_engine::file_access::AutomationRoots> {
    gridcraft_engine::file_access::AutomationRoots::none()
}

/// Appends the person's text as a user turn; after tool results it joins that user message, so
/// the conversation keeps alternating roles.
#[cfg(test)]
fn push_user_text(history: &mut Vec<Json>, text: &str) {
    push_user_content(history, text, Vec::new());
}

/// Adds the person's message, after its attachments, to the conversation; after tool results it
/// joins their user turn.
fn push_user_content(history: &mut Vec<Json>, text: &str, mut blocks: Vec<Json>) {
    if !text.is_empty() {
        blocks.push(json!({"type": "text", "text": text}));
    }
    if let Some(last) = history.last_mut()
        && last["role"] == "user"
        && let Some(content) = last["content"].as_array_mut()
    {
        content.extend(blocks);
        return;
    }
    history.push(json!({"role": "user", "content": blocks}));
}

// ---------------------------------------------------------------------------------------------
// The pane
// ---------------------------------------------------------------------------------------------

/// Prompts offered on an empty conversation; a click sends one.
const SUGGESTIONS: &[&str] =
    &["Summarize this sheet", "Add a total row under the data", "Make the header row bold and colored", "Create a chart from the selection"];

/// The pane's body (its frame and title bar are `panes::show`'s): the conversation as bubbles, the
/// person's on the right, and a rounded message box with a send button at the bottom.
pub fn pane(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    if cfg!(target_arch = "wasm32") {
        ui.label(lang.tr("The AI Assistant is available in the desktop app."));
        return;
    }
    if !app.assistant.ready() {
        // The setup screens scroll too, so a short window never cuts them off.
        egui::ScrollArea::vertical().id_salt("assistant-setup").auto_shrink([false, false]).show(ui, |ui| {
            app.assistant.check_sign_in();
            sign_in_form(app, ui, &t);
        });
        return;
    }
    let area = ui.available_rect_before_wrap();
    app.assistant.drop_rect = Some(area);
    if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
        ui.painter().rect_stroke(area, 10.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
        ui.painter().text(area.center(), egui::Align2::CENTER_CENTER, lang.tr("Drop files to attach them"), theme::ui_bold(BODY_SIZE), t.accent);
    }
    let composer_height = if app.assistant.composer_height > 0.0 { app.assistant.composer_height } else { 96.0 };
    let transcript_height = (ui.available_height() - composer_height - 8.0).max(60.0);
    let stick = std::mem::take(&mut app.assistant.stick_to_bottom);
    let mut suggestion = None;
    // A solid scroll bar, drawn all the time beside the conversation (the theme's bars only show on hover).
    ui.style_mut().spacing.scroll = egui::style::ScrollStyle::solid();
    egui::ScrollArea::vertical()
        .max_height(transcript_height)
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        // Always shown, so a long conversation plainly has more above.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .show(ui, |ui| {
            if app.assistant.transcript.is_empty() {
                suggestion = welcome(ui, &t, lang);
            }
            for e in &app.assistant.transcript {
                entry(ui, &t, e);
                ui.add_space(6.0);
            }
            if app.assistant.busy() {
                ui.horizontal(|ui| {
                    spark(ui, 16.0);
                    ui.spinner();
                    ui.label(egui::RichText::new(lang.tr("Working on it…")).color(t.text_dim));
                });
            }
            if stick {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        });
    if let Some(text) = suggestion {
        app.assistant.send(&ctx, text);
    }
    ui.add_space(6.0);
    composer(app, ui, &t, &ctx);
}

/// The assistant's mark, drawn at `size` points.
fn spark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    crate::icons::paint(ui.painter(), rect, crate::icons::Icon::Sparkle, Tokens::get(ui.ctx()).text);
}

/// The greeting and suggestion chips of an empty conversation; the chip clicked, if any.
fn welcome(ui: &mut Ui, t: &Tokens, lang: crate::i18n::Language) -> Option<String> {
    let mut picked = None;
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        spark(ui, 40.0);
        ui.add_space(8.0);
        ui.label(egui::RichText::new(lang.tr("How can I help with this workbook?")).font(theme::ui_bold(16.0)).color(t.text));
        ui.label(egui::RichText::new(lang.tr("Ask for a change and keep working: I edit the open workbook while you do.")).color(t.text_dim));
        ui.label(egui::RichText::new(lang.tr("Attach pictures, PDFs or spreadsheets with + or by dropping them here.")).small().color(t.text_dim));
    });
    ui.add_space(12.0);
    for s in SUGGESTIONS {
        let chip = egui::Frame::NONE
            .fill(t.window)
            .stroke(egui::Stroke::new(1.0, t.input_border))
            .corner_radius(12.0)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(lang.tr(s)).color(t.text));
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        chip.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, lang.tr(s)));
        if chip.hovered() {
            ui.painter().rect_stroke(chip.rect, 12.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
        }
        if chip.clicked() {
            picked = Some(lang.tr(s).to_string());
        }
        ui.add_space(6.0);
    }
    picked
}

/// The rounded message box: the text field, and a round send (or stop) button in its corner.
fn composer(app: &mut SheetApp, ui: &mut Ui, t: &Tokens, ctx: &egui::Context) {
    let lang = app.ui.language;
    let busy = app.assistant.busy();
    let mut send = false;
    let top = ui.cursor().top();
    let frame = egui::Frame::NONE
        .fill(t.input_bg)
        .stroke(egui::Stroke::new(1.0, t.input_border))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            attachment_chips(app, ui, t);
            // The send button first, from the right, so the field takes exactly the width left. Top
            // aligned: a row aligned to the bottom would stretch down to the end of the pane.
            let field = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let (label, tip) = if busy { ("■", lang.tr("Stop")) } else { ("➤", lang.tr("Send (Enter)")) };
                    let can = busy || !app.assistant.draft.trim().is_empty() || !app.assistant.pending.is_empty();
                    let fill = if can { t.accent } else { t.text_disabled };
                    let b = ui.add_enabled(
                        can,
                        egui::Button::new(egui::RichText::new(label).color(t.on_accent).size(14.0))
                            .fill(fill)
                            .corner_radius(14.0)
                            .min_size(egui::vec2(28.0, 28.0)),
                    );
                    b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can, tip));
                    if b.on_hover_text(tip).clicked() {
                        if busy {
                            app.assistant.stop();
                        } else {
                            send = true;
                        }
                    }
                    let width = ui.available_width();
                    egui::ScrollArea::vertical()
                        .id_salt("assistant-draft")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            ui.add_enabled(
                                !busy,
                                egui::TextEdit::multiline(&mut app.assistant.draft)
                                    .hint_text(lang.tr("Ask anything about this workbook"))
                                    .font(theme::ui_font(BODY_SIZE))
                                    .frame(egui::Frame::NONE)
                                    .desired_rows(2)
                                    .desired_width(width - 4.0),
                            )
                        })
                        .inner
                })
                .inner;
            let enter = field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
            ui.horizontal_wrapped(|ui| {
                let menu = ui.menu_button(egui::RichText::new("+").size(16.0), |ui| {
                    if let Some(pick) = &app.services.pick_attachments
                        && ui.button(lang.tr("📎  Attach files…")).on_hover_text(lang.tr("Pictures, PDFs, spreadsheets or text files")).clicked()
                    {
                        let paths = pick();
                        app.assistant.attach_paths(&paths);
                        ui.close();
                    }
                    if ui.add_enabled(!busy, egui::Button::new(lang.tr("✚  New chat"))).clicked() {
                        app.assistant.clear();
                        ui.close();
                    }
                });
                menu.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, lang.tr("Add files or start a new chat")));
                menu.response.on_hover_text(lang.tr("Attach files, or start a new chat"));
                ui.menu_button("⚙", |ui| settings_menu(app, ui)).response.on_hover_text(lang.tr("Assistant settings"));
                pickers(app, ui, busy);
            });
            if enter && !busy {
                send = true;
            }
            field
        });
    let height = ui.cursor().top() - top;
    if (height - app.assistant.composer_height).abs() > 0.5 {
        app.assistant.composer_height = height;
        ctx.request_repaint();
    }
    if send {
        let text = std::mem::take(&mut app.assistant.draft);
        app.assistant.send(ctx, text);
        frame.inner.request_focus();
    }
}

/// The files attached to the next message, each with a button that takes it off.
fn attachment_chips(app: &mut SheetApp, ui: &mut Ui, t: &Tokens) {
    let lang = app.ui.language;
    if app.assistant.pending.is_empty() {
        return;
    }
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        for (i, a) in app.assistant.pending.iter().enumerate() {
            egui::Frame::NONE.fill(t.accent_soft).corner_radius(8.0).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                ui.label(egui::RichText::new(format!("📎 {}", a.name)).color(t.text));
                let x = ui.small_button("✕");
                x.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Remove {}", a.name)));
                if x.on_hover_text(lang.tr("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        }
    });
    if let Some(i) = remove {
        app.assistant.pending.remove(i);
    }
    ui.add_space(4.0);
}

/// `assistant.ask {text, files?}` from a script or agent: opens the pane and sends the message, with
/// the files (each must be readable under the request's file confinement) attached.
pub fn ask(app: &mut SheetApp, ctx: &egui::Context, p: &Json) -> Result<Json, String> {
    let text = p.get("text").and_then(Json::as_str).unwrap_or("").trim().to_string();
    let files: Vec<String> = p.get("files").and_then(Json::as_array).into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
    if text.is_empty() && files.is_empty() {
        return Err("missing `text`".into());
    }
    app.grid.pane = Some(PANE.to_string());
    let a = &mut app.assistant;
    if a.busy() {
        return Err("The assistant is still answering the last message.".into());
    }
    if !a.ready() {
        return Err("The assistant isn't ready: open its pane and sign in first.".into());
    }
    for f in &files {
        gridcraft_engine::file_access::check_read(f)?;
    }
    let before = a.transcript.len();
    a.attach_paths(&files);
    if a.transcript.len() > before {
        return Err("A file couldn't be attached; see the pane.".into());
    }
    a.send(ctx, text);
    Ok(json!({"sent": true}))
}

/// `assistant.inspect`: the conversation as the pane shows it, and whether a turn is running.
pub fn inspect(app: &SheetApp) -> Json {
    let a = &app.assistant;
    let entries: Vec<Json> = a
        .transcript
        .iter()
        .map(|e| match e {
            Entry::User(t) => json!({"user": t}),
            Entry::Assistant(t) => json!({"assistant": t}),
            Entry::Action { label, ok } => json!({"action": label, "ok": ok}),
            Entry::Files(names) => json!({"files": names}),
            Entry::Notice(t) => json!({"notice": t}),
        })
        .collect();
    json!({"busy": a.busy(), "ready": a.ready(), "model": a.model(), "effort": a.effort(), "pending": a.pending.iter().map(|f| f.name.clone()).collect::<Vec<_>>(), "transcript": entries})
}

/// Files dropped on the window: those dropped on the open assistant pane are attached to the next
/// message; the others are given back, to open as workbooks.
pub fn take_drops(app: &mut SheetApp, ctx: &egui::Context, paths: Vec<String>) -> Vec<String> {
    if paths.is_empty() || app.grid.pane.as_deref() != Some(PANE) || !app.assistant.ready() {
        return paths;
    }
    let over_pane = match (app.assistant.drop_rect, ctx.input(|i| i.pointer.latest_pos())) {
        (Some(rect), Some(pos)) => rect.contains(pos),
        // No pointer position during the drag: the open assistant takes the files.
        _ => true,
    };
    if !over_pane {
        return paths;
    }
    app.assistant.attach_paths(&paths);
    ctx.request_repaint();
    Vec::new()
}

/// The model and effort pickers of the composer.
fn pickers(app: &mut SheetApp, ui: &mut Ui, busy: bool) {
    let lang = app.ui.language;
    let a = &mut app.assistant;
    let mut model = a.model();
    let model_name = MODELS.iter().find(|(id, _)| *id == model).map_or(model.clone(), |(_, n)| (*n).to_string());
    let mut effort = a.effort();
    let effort_name = EFFORTS.iter().find(|(id, _)| *id == effort).map_or(effort.clone(), |(_, n)| lang.tr(n).to_string());
    ui.add_enabled_ui(!busy, |ui| {
        egui::ComboBox::from_id_salt("assistant-model")
            .selected_text(model_name)
            .width(92.0)
            .show_ui(ui, |ui| {
                for (id, name) in MODELS {
                    ui.selectable_value(&mut model, (*id).to_string(), *name);
                }
            })
            .response
            .on_hover_text(lang.tr("Model"));
        egui::ComboBox::from_id_salt("assistant-effort")
            .selected_text(effort_name)
            .width(84.0)
            .show_ui(ui, |ui| {
                for (id, name) in EFFORTS {
                    ui.selectable_value(&mut effort, (*id).to_string(), lang.tr(name));
                }
            })
            .response
            .on_hover_text(lang.tr("Effort: how hard the model thinks. Higher is more thorough and slower."));
    });
    if model != a.model() || effort != a.effort() {
        a.model = model;
        a.effort = effort;
        a.save_choices();
    }
}

/// The text size of the conversation and the message field.
const BODY_SIZE: f32 = 14.0;

fn look(t: &Tokens) -> markdown::Look {
    markdown::Look {
        body: theme::ui_font(BODY_SIZE),
        bold: theme::ui_bold(BODY_SIZE),
        mono: egui::FontId::monospace(BODY_SIZE - 1.0),
        text: t.text,
        dim: t.text_dim,
        link: t.accent,
        code_bg: t.hover,
    }
}

/// One entry of the conversation; everything wraps to the pane's width.
fn entry(ui: &mut Ui, t: &Tokens, e: &Entry) {
    let width = ui.available_width();
    match e {
        Entry::User(s) => {
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                egui::Frame::NONE
                    .fill(t.accent_soft)
                    .corner_radius(egui::CornerRadius { nw: 14, ne: 4, sw: 14, se: 14 })
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(width * 0.85);
                        // The bubble sits on the right; its text still reads from the left.
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(s).font(theme::ui_font(BODY_SIZE)).color(t.text)).wrap().selectable(true));
                        });
                    });
            });
        }
        Entry::Assistant(s) => {
            ui.vertical(|ui| {
                ui.set_width(width);
                markdown::show(ui, s, &look(t));
            });
        }
        Entry::Action { label, ok } => {
            let (mark, color) = if *ok { ("✓", t.text_dim) } else { ("✕ Failed:", t.danger) };
            ui.add(egui::Label::new(egui::RichText::new(format!("{mark} {label}")).font(theme::ui_font(BODY_SIZE - 1.5)).color(color)).wrap());
        }
        Entry::Files(names) => {
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                for n in names {
                    egui::Frame::NONE
                        .fill(t.menu_bg)
                        .stroke(egui::Stroke::new(1.0, t.separator))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.set_max_width(width * 0.85);
                            ui.add(
                                egui::Label::new(egui::RichText::new(format!("📎 {n}")).font(theme::ui_font(BODY_SIZE - 1.0)).color(t.text))
                                    .truncate(),
                            );
                        });
                }
            });
        }
        Entry::Notice(s) => {
            egui::Frame::NONE.fill(t.notice_warn_bg).stroke(egui::Stroke::new(1.0, t.notice_warn_border)).corner_radius(8.0).inner_margin(8.0).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(egui::RichText::new(s).font(theme::ui_font(BODY_SIZE)).color(t.text)).wrap().selectable(true));
                },
            );
        }
    }
}

fn sign_in_form(app: &mut SheetApp, ui: &mut Ui, t: &Tokens) {
    let lang = app.ui.language;
    let a = &mut app.assistant;
    ui.label(lang.tr("The assistant uses the Claude API. Sign in with your Claude Console account in the browser, or use an API key."));
    ui.label(
        egui::RichText::new(lang.tr("API use is billed to the Console organization, separately from a Claude subscription."))
            .small()
            .color(t.text_dim),
    );
    ui.add_space(8.0);
    if a.check.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(lang.tr("Looking for a sign-in…"));
        });
    } else if a.login.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(lang.tr("Approve the sign-in in your browser…"));
        });
        if let Some(url) = a.login_url.clone() {
            if ui.button(lang.tr("Open the sign-in page again")).clicked() {
                a.auth_error = auth::open_in_browser(&url).err();
            }
            ui.label(egui::RichText::new(lang.tr("Or copy this link into your browser:")).small().color(t.text_dim));
            let mut shown = url;
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(f32::INFINITY));
        }
    } else if auth::find_ant().is_some() {
        if ui.button(lang.tr("Sign in with browser")).clicked() {
            let ctx = ui.ctx().clone();
            a.start_login(&ctx);
        }
    } else {
        ui.label(lang.tr("To sign in with the browser, install the Claude CLI (ant), then open this pane again."));
        ui.hyperlink_to(lang.tr("How to install the Claude CLI"), auth::CLI_DOCS);
        if ui.button(lang.tr("Check again")).clicked() {
            a.checked = false;
        }
    }
    if let Some(e) = &a.auth_error {
        ui.label(egui::RichText::new(e).color(t.text));
    }
    ui.add_space(10.0);
    ui.separator();
    ui.label(lang.tr("Or use an API key (or set ANTHROPIC_API_KEY before starting the app):"));
    ui.add(egui::TextEdit::singleline(&mut a.key_draft).password(true).hint_text(lang.tr("API key")).desired_width(f32::INFINITY));
    if let Some(dir) = &a.settings_dir {
        ui.label(egui::RichText::new(format!("Kept in {} (readable only by you).", dir.join(KEY_FILE).display())).small().color(t.text_dim));
    }
    if ui.add_enabled(!a.key_draft.trim().is_empty(), egui::Button::new(lang.tr("Save key"))).clicked() {
        let key = std::mem::take(&mut a.key_draft);
        a.auth_error = a.save_key(&key).err();
    }
}

fn settings_menu(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    let a = &mut app.assistant;
    ui.label(egui::RichText::new(lang.tr("Claude API")).strong());
    if let Some(c) = a.credential() {
        ui.label(egui::RichText::new(c.describe()).small());
    }
    ui.label(egui::RichText::new(lang.tr("API use is billed to the Console organization.")).small());
    if a.saved_key.is_some() && ui.button(lang.tr("Forget the saved API key")).clicked() {
        a.forget_key();
        ui.close();
    }
}

// ---------------------------------------------------------------------------------------------
// The worker thread: the tool-use loop against the Messages API
// ---------------------------------------------------------------------------------------------

struct Worker {
    credential: Credential,
    model: String,
    effort: String,
    history: Vec<Json>,
    window: Window,
    stop: Arc<AtomicBool>,
}

/// The way back to the window from a thread: tool calls to run there, and what to show.
#[derive(Clone)]
struct Window {
    requests: Sender<ControlRequest>,
    events: Sender<Event>,
    ctx: egui::Context,
}

impl Window {
    fn emit(&self, ev: Event) {
        let _ = self.events.send(ev);
        self.ctx.request_repaint();
    }

    /// Runs one of the assistant's tools in the window, noting commands and failures in the
    /// conversation: the output, and whether it worked.
    fn run_tool(&self, name: &str, input: &Json) -> (String, bool) {
        match request_for(name, input) {
            Err(e) => (e, false),
            Ok((method, params, label)) => {
                let (out, ok) = self.call(&method, params);
                if name == "run_command" || !ok {
                    self.emit(Event::Action { label: if ok { label } else { format!("{label}: {}", first_line(&out)) }, ok });
                }
                (out, ok)
            }
        }
    }

    /// Sends one request to the window and waits for its reply.
    fn call(&self, method: &str, params: Json) -> (String, bool) {
        let (req, rx) = ControlRequest::new(method, params);
        let state = req.state.clone();
        if self.requests.send(req).is_err() {
            return ("The window closed.".into(), false);
        }
        self.ctx.request_repaint();
        let reply = match rx.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(v) => v,
            Err(_) => {
                if ControlRequest::abandon(&state) {
                    return ("The window didn't answer in time; the command was not run.".into(), false);
                }
                match rx.recv() {
                    Ok(v) => v,
                    Err(_) => return ("The window closed.".into(), false),
                }
            }
        };
        let ok = reply["ok"].as_bool().unwrap_or(false);
        let out = if ok { reply["result"].to_string() } else { reply["error"].as_str().unwrap_or("failed").to_string() };
        (cap(out), ok)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn(w: Worker) -> Result<(), String> {
    std::thread::Builder::new().name("assistant".into()).spawn(move || w.run()).map(|_| ()).map_err(|e| format!("Couldn't start the assistant: {e}"))
}

/// The browser build has no threads to wait on the API with: the turn ends at once, with the
/// reason (`post`).
#[cfg(target_arch = "wasm32")]
fn spawn(w: Worker) -> Result<(), String> {
    w.run();
    Ok(())
}

/// Longest tool result passed back to the model, in bytes; a larger one is cut with a note so the
/// model can ask for a smaller range.
const MAX_TOOL_RESULT: usize = 200_000;
/// Model turns in one exchange before the assistant stops and says so.
const MAX_STEPS: usize = 60;

const SYSTEM_PROMPT: &str = "You are the AI Assistant built into GridCraft, a spreadsheet app. You work on the workbook that is open in the window, through tools that run GridCraft's own commands. The person can keep editing the workbook while you work, so read the cells you are about to change right before changing them, and don't overwrite what they did meanwhile unless they asked.

How to work:
- Use inspect_workbook to see the sheets, used ranges, tables and the current selection; read_range and get_cell to read values and formulas.
- Use list_commands with a search word to find the right command id and its parameters before running an unfamiliar command; run_command runs it. Primitives such as cell.set {cell, input} and range.setValues are the most direct way to write data and formulas; ribbon commands such as home.bold act on the selection, so set the selection first with selection.set.
- Every change goes on the undo stack: the person can undo it.
- If a command fails, read the error and try a different way; if something can't be done with the available commands, say so plainly instead of pretending it worked.
- Keep replies short. Answer in the language the person writes in.";

fn tools() -> Json {
    json!([
        {
            "name": "inspect_workbook",
            "description": "Summary of the open workbook: sheets, used ranges, tables, charts, defined names, the current selection and undo history.",
            "input_schema": {"type": "object", "properties": {}, "additionalProperties": false}
        },
        {
            "name": "read_range",
            "description": "Values of a range (A1 notation, e.g. \"A1:D20\"); the used range of the sheet when no range is given. Set formulas to get formulas instead of values, formatted to get the displayed text.",
            "input_schema": {"type": "object", "properties": {
                "range": {"type": "string"},
                "sheet": {"type": "string", "description": "Sheet name; the active sheet when omitted."},
                "formulas": {"type": "boolean"},
                "formatted": {"type": "boolean"}
            }, "additionalProperties": false}
        },
        {
            "name": "get_cell",
            "description": "One cell: value, formula, displayed text, style, merge, comment and link. The active cell when no cell is given.",
            "input_schema": {"type": "object", "properties": {"cell": {"type": "string"}}, "additionalProperties": false}
        },
        {
            "name": "list_commands",
            "description": "GridCraft's commands: id, label, ribbon place, shortcut and parameter docs. Always pass a search word (matched against id, label and ribbon path), e.g. \"sort\", \"chart\", \"bold\", \"cell.\".",
            "input_schema": {"type": "object", "properties": {"search": {"type": "string"}}, "required": ["search"], "additionalProperties": false}
        },
        {
            "name": "run_command",
            "description": "Runs one GridCraft command by id with its parameters (see list_commands), on the active workbook, and returns its result or error.",
            "input_schema": {"type": "object", "properties": {
                "command": {"type": "string", "description": "Command id, e.g. cell.set, selection.set, home.bold, data.sortAscending."},
                "params": {"type": "object", "description": "The command's parameters; {} for none."}
            }, "required": ["command"], "additionalProperties": false}
        }
    ])
}

/// The control request a tool call stands for, and a short label for the transcript.
fn request_for(name: &str, input: &Json) -> Result<(String, Json, String), String> {
    let s = |k: &str| input.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    Ok(match name {
        "inspect_workbook" => ("document.inspect".into(), json!({}), "Looked at the workbook".into()),
        "read_range" => {
            let mut p = serde_json::Map::new();
            for k in ["range", "sheet", "formulas", "formatted"] {
                if let Some(v) = input.get(k) {
                    p.insert(k.into(), v.clone());
                }
            }
            let what = if s("range").is_empty() { "the used range".to_string() } else { s("range") };
            ("sheet.read".into(), Json::Object(p), format!("Read {what}"))
        }
        "get_cell" => {
            let p = if s("cell").is_empty() { json!({}) } else { json!({"cell": s("cell")}) };
            ("cell.get".into(), p, format!("Read cell {}", if s("cell").is_empty() { "(active)".into() } else { s("cell") }))
        }
        "list_commands" => ("engine.commands".into(), json!({"search": s("search")}), format!("Looked up commands: {}", s("search"))),
        "run_command" => {
            let command = s("command");
            if command.is_empty() {
                return Err("missing `command`".into());
            }
            let params = input.get("params").cloned().filter(Json::is_object).unwrap_or_else(|| json!({}));
            let label = format!("{command} {}", compact(&params));
            ("engine.execute".into(), json!({"command": command, "params": params}), label)
        }
        other => return Err(format!("unknown tool `{other}`")),
    })
}

/// A one-line, shortened rendering of a command's parameters for the transcript.
fn compact(v: &Json) -> String {
    let s = v.to_string();
    if s == "{}" {
        return String::new();
    }
    if s.chars().count() > 80 { format!("{}…", s.chars().take(80).collect::<String>()) } else { s }
}

impl Worker {
    fn emit(&self, ev: Event) {
        self.window.emit(ev);
    }

    fn run(mut self) {
        let error = self.converse().err();
        let history = std::mem::take(&mut self.history);
        self.emit(Event::Finished { history, error });
    }

    fn converse(&mut self) -> Result<(), String> {
        let base = std::env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| "https://api.anthropic.com".into());
        let url = format!("{}/v1/messages", base.trim_end_matches('/'));
        for _ in 0..MAX_STEPS {
            if self.stop.load(Ordering::SeqCst) {
                return Err("Stopped.".into());
            }
            let mut body = json!({
                "model": self.model,
                "max_tokens": 16000,
                "system": SYSTEM_PROMPT,
                "tools": tools(),
                "thinking": {"type": "adaptive"},
                "output_config": {"effort": self.effort},
                "cache_control": {"type": "ephemeral"},
                "messages": self.history,
            });
            // On a safety decline, let the API retry the request on a suitable model.
            let fallbacks =
                matches!(self.model.as_str(), "claude-opus-5-5" | "claude-opus-5" | "claude-sonnet-5-5" | "claude-fable-5-1" | "claude-fable-5-2");
            if fallbacks {
                body["fallbacks"] = json!("default");
            }
            let beta = fallbacks.then_some("server-side-fallback-2026-07-01");
            let auth = self.credential.header()?;
            let (status, text) = post(&url, auth, beta, body.to_string())?;
            let msg: Json = serde_json::from_str(&text).map_err(|_| format!("The Claude API answered with HTTP {status}."))?;
            if status != 200 {
                let detail = msg["error"]["message"].as_str().unwrap_or("");
                return Err(match status {
                    401 => "The Claude API refused the sign-in or key. Sign in again, or check the key.".into(),
                    429 => format!("The Claude API is rate-limiting requests; try again shortly. {detail}"),
                    _ => format!("The Claude API answered with HTTP {status}: {detail}"),
                });
            }
            let content = msg["content"].as_array().cloned().unwrap_or_default();
            self.history.push(json!({"role": "assistant", "content": content}));
            for b in &content {
                if b["type"] == "text"
                    && let Some(t) = b["text"].as_str()
                    && !t.trim().is_empty()
                {
                    self.emit(Event::Text(t.trim().to_string()));
                }
            }
            match msg["stop_reason"].as_str().unwrap_or("") {
                "tool_use" => {
                    let results = self.run_tools(&content);
                    self.history.push(json!({"role": "user", "content": results}));
                }
                "pause_turn" => {}
                "refusal" => return Err("The model declined this request.".into()),
                "max_tokens" => return Err("The answer was cut off at the length limit.".into()),
                _ => return Ok(()),
            }
        }
        Err(format!("Stopped after {MAX_STEPS} steps; ask again to continue."))
    }

    /// Runs every tool call of one model turn, in order, in the window; one result per call.
    fn run_tools(&self, content: &[Json]) -> Vec<Json> {
        let mut results = Vec::new();
        for b in content.iter().filter(|b| b["type"] == "tool_use") {
            let id = b["id"].clone();
            let name = b["name"].as_str().unwrap_or("");
            if self.stop.load(Ordering::SeqCst) {
                results.push(
                    json!({"type": "tool_result", "tool_use_id": id, "content": "Not run: the person stopped the assistant.", "is_error": true}),
                );
                continue;
            }
            let (out, ok) = self.window.run_tool(name, &b["input"]);
            let mut r = json!({"type": "tool_result", "tool_use_id": id, "content": out});
            if !ok {
                r["is_error"] = json!(true);
            }
            results.push(r);
        }
        results
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(120).collect()
}

fn cap(mut s: String) -> String {
    if s.len() > MAX_TOOL_RESULT {
        let mut end = MAX_TOOL_RESULT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("\n[cut here: the result is too long; read a smaller range]");
    }
    s
}

/// One Messages API request: the HTTP status and the body.
#[cfg(not(target_arch = "wasm32"))]
fn post(url: &str, auth: (&str, String), beta: Option<&str>, body: String) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .http_status_as_error(false)
        // Trust what the operating system trusts, and follow the environment's proxy, as the
        // suite's other hosted-AI calls do (craft-ai-integrations' `ai-http`).
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .proxy(ureq::Proxy::try_from_env())
        .build()
        .into();
    let mut req = agent.post(url).header(auth.0, &auth.1).header("anthropic-version", "2026-10-21").header("content-type", "application/json");
    if let Some(beta) = beta {
        req = req.header("anthropic-beta", beta);
    }
    let mut resp = req.send(body).map_err(|e| format!("Couldn't reach the Claude API: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("The Claude API's answer couldn't be read: {e}"))?;
    Ok((status, text))
}

#[cfg(target_arch = "wasm32")]
fn post(_url: &str, _auth: (&str, String), _beta: Option<&str>, _body: String) -> Result<(u16, String), String> {
    Err("The AI Assistant is available in the desktop app.".into())
}

/// Writes `text` to a file only its owner can read.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(text.as_bytes())
}

/// Opens the pane, or closes it when it is showing.
pub fn toggle(app: &mut SheetApp) {
    if app.grid.pane.as_deref() == Some(PANE) {
        app.grid.pane = None;
    } else {
        app.grid.pane = Some(PANE.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_job() -> (SheetApp, Sender<ControlRequest>, Sender<Event>) {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, crate::Services::default());
        let (req_tx, req_rx) = std::sync::mpsc::channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        app.assistant.job = Some(Job { requests: req_rx, events: ev_rx, stop: Arc::default() });
        (app, req_tx, ev_tx)
    }

    /// A tool call from the worker thread changes the open workbook at the window's next pass, as
    /// an agent's request does, and the reply goes back to the thread.
    #[test]
    fn tool_calls_change_the_workbook_between_frames() {
        let (mut app, requests, _events) = app_with_job();
        let ctx = egui::Context::default();
        let (method, params, _) =
            request_for("run_command", &json!({"command": "cell.set", "params": {"cell": "B2", "input": "42"}})).expect("a known tool");
        let (req, reply) = ControlRequest::new(method, params);
        requests.send(req).expect("the job is listening");
        poll(&mut app, &ctx);
        assert_eq!(reply.try_recv().expect("answered in the same pass")["ok"], json!(true));
        let (method, params, _) = request_for("get_cell", &json!({"cell": "B2"})).expect("a known tool");
        let (req, reply) = ControlRequest::new(method, params);
        requests.send(req).expect("the job is listening");
        poll(&mut app, &ctx);
        let cell = reply.try_recv().expect("answered");
        assert!(cell["result"].to_string().contains("42"), "{cell}");
        assert!(app.assistant.busy(), "the turn goes on until the thread reports it finished");
    }

    /// The assistant can't widen its own permissions or close the window, and can't reach control
    /// methods beyond reading and running commands (synthetic input, screenshots, open/save paths).
    #[test]
    fn refused_commands_and_methods_do_not_run() {
        let (mut app, requests, _events) = app_with_job();
        let ctx = egui::Context::default();
        for (method, params) in [
            ("engine.execute", json!({"command": "options.agents", "params": {"readRoot": "/"}})),
            ("ui.text", json!({"text": "x"})),
            ("app.save", json!({"path": "/tmp/x.xlsx"})),
        ] {
            let (req, reply) = ControlRequest::new(method, params);
            requests.send(req).expect("the job is listening");
            poll(&mut app, &ctx);
            assert_eq!(reply.try_recv().expect("answered")["ok"], json!(false), "{method}");
        }
        assert!(app.synthetic.is_empty());
    }

    /// The thread's last report ends the turn and hands back the conversation.
    #[test]
    fn finishing_hands_back_the_history() {
        let (mut app, _requests, events) = app_with_job();
        let history = vec![json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})];
        events.send(Event::Text("Hello".into())).expect("listening");
        events.send(Event::Finished { history: history.clone(), error: None }).expect("listening");
        poll(&mut app, &egui::Context::default());
        assert!(!app.assistant.busy());
        assert_eq!(app.assistant.history, history);
        assert!(matches!(app.assistant.transcript.last(), Some(Entry::Assistant(t)) if t == "Hello"));
    }

    /// After tool results, the person's next message joins that user turn instead of making two
    /// user turns in a row.
    #[test]
    fn a_message_after_tool_results_joins_their_turn() {
        let mut h = vec![json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]})];
        push_user_text(&mut h, "next");
        assert_eq!(h.len(), 1);
        h.push(json!({"role": "assistant", "content": [{"type": "text", "text": "done"}]}));
        push_user_text(&mut h, "again");
        assert_eq!(h.len(), 3);
    }
}
