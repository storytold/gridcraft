//! Programmatic control of the running app (agents, tests, MCP).
//!
//! Methods (JSON lines over the host's transport, see `docs/control-protocol.md`):
//! - `engine.execute {command, params}` — run any engine or UI command
//! - `engine.commands {search?}` — every command with enablement and params docs
//! - `document.inspect`, `sheet.read {range?}`, `cell.get {cell?}` — read state
//! - `ui.inspect` — UI state (ribbon tab, editor, dialog, selected object, grid geometry, perf)
//! - `ui.object.select {id?, kind?}` — select a floating object; replies with its rect
//! - `ui.click {x, y, button?, count?, shift?, cmd?, alt?}`, `ui.drag {x, y, toX, toY}`,
//!   `ui.move {x, y}` — real pointer input in window points
//! - `ui.cell.click {cell}`, `ui.cell.drag {from, to}` — pointer input on a cell's centre
//! - `ui.key {key, shift?, cmd?, alt?, ctrl?}`, `ui.text {text}` — keyboard input
//! - `ui.ribbon {tab}`, `ui.dialog {name}`, `ui.dialog.set {field, value}`,
//!   `ui.dialog.confirm`, `ui.dialog.cancel`, `ui.message.dismiss`
//! - `ui.edit.begin {text?}`, `ui.edit.commit {move?}`, `ui.edit.cancel`
//! - `ui.screenshot {path?}` — PNG of the window (base64 when no path); animations are settled
//! - `ui.resize {width, height}`, `ui.set {dark?, formulaBar?, ribbonCollapsed?, animations?}`
//! - `app.open {path, password?}`, `app.save {path?}`, `app.quit`

use std::sync::mpsc::Sender;

use crate::capture::CaptureSlot;
use gridcraft_engine::core::CellRef;
use serde_json::{Value as Json, json};

use crate::{SheetApp, model_pivot_pane};

mod screenshots;
mod synthetic;

pub use screenshots::{
    CaptureGeometry, SCREENSHOT_DOCUMENT_CHANGED, SCREENSHOT_MAX_AGGREGATE_BYTES, SCREENSHOT_MAX_BASE64_BYTES, SCREENSHOT_MAX_ENCODING_BYTES,
    SCREENSHOT_MAX_IMAGE_BYTES, SCREENSHOT_MAX_PEAK_BYTES, SCREENSHOT_MAX_REQUESTS, SCREENSHOT_MAX_RETRIES, SCREENSHOT_VIEWPORT_CHANGED, Shots,
    UNKNOWN_CAPTURE_BYTES, drain_screenshots, encoding_working_bytes, issue_screenshots, save_image,
};
use screenshots::{Shot, check_encoding_budget, check_peak_budget, reject_shot};
#[cfg(test)]
use screenshots::{base64_len, png_worst_bytes, validate_image};
pub(crate) use screenshots::{current_capture_geometry, note_capture_geometry};
pub use synthetic::{MAX_QUEUED_SYNTHETIC_BYTES, MAX_QUEUED_SYNTHETIC_EVENTS, MAX_SYNTHETIC_TEXT_BYTES};
use synthetic::{cell_center, key_from, modifiers, push_click, push_drag, push_key, push_move, push_text};

pub type ControlResponse = Json;

pub struct ControlRequest {
    pub method: String,
    pub params: Json,
    pub reply: Sender<ControlResponse>,
    /// Who has the request: [`PENDING`], [`TAKEN`] (the app runs it) or [`ABANDONED`] (the sender
    /// gave up waiting, so the app must not run it late: a client told its request timed out had
    /// it applied anyway on the next UI pass, and an agent that retried ran it twice (#1914).
    pub state: std::sync::Arc<std::sync::atomic::AtomicU8>,
}

/// Queued, not yet run.
pub const PENDING: u8 = 0;
/// The app has started it: it will answer.
pub const TAKEN: u8 = 1;
/// Its sender gave up waiting (the reply timeout expired): it is dropped unrun.
pub const ABANDONED: u8 = 2;

impl ControlRequest {
    pub fn new(method: impl Into<String>, params: Json) -> (Self, std::sync::mpsc::Receiver<ControlResponse>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (Self { method: method.into(), params, reply: tx, state: Default::default() }, rx)
    }

    /// Claim the request for running; false when its sender already gave up on it.
    pub fn take(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.state.compare_exchange(PENDING, TAKEN, Ordering::SeqCst, Ordering::SeqCst).is_ok() || self.state.load(Ordering::SeqCst) == TAKEN
    }

    /// Give up on the request; false when the app has already started it (it will answer).
    pub fn abandon(state: &std::sync::atomic::AtomicU8) -> bool {
        use std::sync::atomic::Ordering;
        state.compare_exchange(PENDING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst).is_ok() || state.load(Ordering::SeqCst) == ABANDONED
    }
}

pub enum Outcome {
    Done(Json),
    Screenshot { path: Option<String> },
}

fn ok(v: Json) -> Outcome {
    Outcome::Done(json!({"ok": true, "result": v}))
}
fn err(e: impl std::fmt::Display) -> Outcome {
    Outcome::Done(json!({"ok": false, "error": e.to_string()}))
}
fn wrap(r: Result<Json, String>) -> Outcome {
    match r {
        Ok(v) => ok(v),
        Err(e) => err(e),
    }
}

/// Runs a command for an agent. Commands that move the selection scroll the active cell into
/// view, as the Go To dialog, the Name Box and the arrow keys do.
fn run(app: &mut SheetApp, id: &str, params: Json) -> Result<Json, String> {
    let r = app.run(id, params);
    if r.is_ok() && matches!(id, "edit.goTo" | "edit.goToSpecial" | "selection.set" | "selection.move") {
        app.grid.ensure_visible = true;
    }
    r
}

/// [`run`] in another window (`window` or `doc` from the request), bringing back the active
/// window afterwards unless the command itself switched windows.
fn run_in(app: &mut SheetApp, target: gridcraft_engine::Target, id: &str, params: Json) -> Result<Json, String> {
    let guard = app.session.enter_target(target).map_err(|e| e.to_string())?;
    let r = run(app, id, params);
    app.session.leave_target(guard);
    r
}

/// A command called by its id as the method. Its params may name a `window` or `doc` to act in,
/// except for the window commands, whose own params those are.
fn direct(app: &mut SheetApp, id: &str, p: &Json, via_app: bool) -> Result<Json, String> {
    let mut params = p.clone();
    let target = if gridcraft_engine::windows::is_window_command(id) {
        gridcraft_engine::Target::Active
    } else {
        let t = gridcraft_engine::Target::from_json(p).map_err(|e| e.to_string())?;
        if let Some(o) = params.as_object_mut() {
            o.remove("window");
            o.remove("doc");
        }
        t
    };
    if via_app {
        return run_in(app, target, id, params);
    }
    let guard = app.session.enter_target(target).map_err(|e| e.to_string())?;
    let r = app.session.run(id, params);
    app.session.leave_target(guard);
    r
}

pub fn inspect(app: &SheetApp, ctx: &egui::Context) -> Json {
    let r = ctx.content_rect();
    let v = app.view();
    json!({
        "ui": serde_json::to_value(&app.ui).unwrap_or_default(),
        "window": [r.width(), r.height()],
        "grid": app.grid.cells_rect.map(|c| json!([c.left(), c.top(), c.width(), c.height()])),
        "scroll": [v.scroll.x, v.scroll.y],
        "editor": app.editor.as_ref().map(|e| editor_json(app, e)),
        "dialog": app.dialog.as_ref().map(|d| json!({"name": d.name, "title": d.title, "values": d.values, "tab": d.tab})),
        "backstage": app.backstage.as_ref().map(|b| b.page.id()),
        "message": app.message.as_ref().map(|(t, m)| json!({"title": t, "text": m})),
        "selectedObject": app.selected_object,
        // The id when the selection is a chart, as before `selectedObject`.
        "selectedChart": app.selected_chart(),
        "mode": format!("{:?}", app.session.mode),
        "documents": app.session.documents().iter().map(|d| json!({"title": d.display_title(), "dirty": d.is_dirty()})).collect::<Vec<_>>(),
        "activeDocument": app.session.active_index(),
        "windows": app.session.window_list(),
        "activeWindow": app.session.active_window(),
        "perf": {"frameMs": app.perf.frame_ms, "gridMs": app.perf.grid_ms, "fps": app.perf.fps},
    })
}

/// The open edit, for `ui.inspect`. The draft is left out (`text` is null, `hidden` true) while
/// its cell's code is hidden on a protected sheet, checked now: a protection command earlier in
/// the same batch runs before the next frame. That holds for a draft in Python mode, and for a
/// draft that began on a Python cell's code, since leaving Python mode keeps the code as an
/// ordinary draft; a draft typed over a Python cell holds only what was typed. The sheet is the
/// draft's own, found by identity: a sheet inserted, deleted or moved in the same batch puts
/// another at its index. With its sheet gone, such a draft is left out too.
fn editor_json(app: &SheetApp, e: &crate::editor::EditState) -> Json {
    let code = e.python || e.py_cell;
    let hidden = code
        && app.session.documents().iter().find(|d| d.uid == e.doc).is_some_and(|d| match e.sheet_in(&d.wb).and_then(|i| d.wb.sheet(i)) {
            Some(sh) => gridcraft_engine::display::formula_hidden(&d.wb, sh, e.cell),
            None => true,
        });
    let text = if hidden { Json::Null } else { json!(e.text) };
    json!({"cell": e.cell.a1(), "text": text, "hidden": hidden, "formulaBar": e.from_formula_bar, "point": e.can_point(), "python": e.python})
}

/// `ui.dialog.cancel`: closes the open dialog as its Cancel button does, going back to the sheet
/// and selection from before a reference box picked.
fn dialog_cancel(app: &mut SheetApp) -> Outcome {
    // The macro step editor's draft, overlays and debug run go with its own close.
    if app.dialog.as_ref().is_some_and(|d| d.name == "macroEditor") {
        return match crate::macro_editor::close_now(app) {
            Ok(()) => ok(Json::Null),
            Err(e) => err(e),
        };
    }
    // Back to the sheet and selection from before a reference box picked, as Cancel does.
    // When the dialog's sheet can't be shown again (a text-box draft on the picked sheet
    // could not be saved), the dialog stays and the script gets the reason; the window's
    // Cancel closes it and shows the reason, since a person can see the message.
    // A dialog whose own sheet was deleted (found by identity, so a new sheet given its
    // name does not count) replies `{"sheetDeleted": true}`: the sheet shown is not the
    // dialog's, and a script stops before running the dialog's command itself.
    let mut deleted = false;
    if let Some(mut d) = app.dialog.take() {
        deleted = d.home_sheet_deleted(app);
        if let Err(e) = d.end_pick(app) {
            app.dialog = Some(d);
            return err(e);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            app.agent_dialog_roots.remove(&d.id);
            if app.agent_dialog_seen.as_ref().is_some_and(|(id, _)| *id == d.id) {
                app.agent_dialog_seen = None;
            }
        }
    }
    ok(if deleted { json!({"sheetDeleted": true}) } else { Json::Null })
}

/// `ui.object.select {id?, kind?}`: selects the object with that id on the active sheet (its kind
/// is found from the id when left out, and must match when given); no `id` clears the selection.
/// Replies with the object and its rect in window points, for `ui.click` and `ui.drag`.
fn select_object(app: &mut SheetApp, p: &Json) -> Outcome {
    use gridcraft_engine::model::{ObjKind, ObjRef};
    let Some(id) = p.get("id").and_then(Json::as_u64) else {
        app.selected_object = None;
        return ok(Json::Null);
    };
    let Some(sh) = app.session.active().and_then(|d| d.wb.active()) else { return err("no document") };
    let found = u32::try_from(id).ok().and_then(|id| match p.get("kind").and_then(Json::as_str) {
        Some(k) => ObjKind::parse(k).map(|k| ObjRef::new(k, id)).filter(|o| sh.has_object(*o)),
        None => sh.object_ref(id),
    });
    let Some(o) = found else { return err("no such object on the active sheet") };
    let rect = app.grid.rect.and_then(|r| {
        let geo = crate::grid::Geo::new(sh, r, app.view().scroll);
        crate::chartview::object_rect(&geo, sh, o).map(|r| geo.mirror_rect(r))
    });
    app.selected_object = Some(o);
    ok(json!({"selected": o, "rect": rect.map(|r| [r.left(), r.top(), r.width(), r.height()])}))
}

/// Keeps the commands whose id, label or ribbon path contains `search` (case-insensitive); `None` keeps all.
fn filter_commands(commands: Vec<Json>, search: Option<&str>) -> Vec<Json> {
    let Some(q) = search.map(str::to_ascii_lowercase) else { return commands };
    let has = |c: &Json, k: &str| c.get(k).and_then(Json::as_str).is_some_and(|v| v.to_ascii_lowercase().contains(&q));
    let in_menu = |c: &Json| {
        let menu = c.get("menu").and_then(Json::as_array);
        menu.is_some_and(|m| m.iter().filter_map(Json::as_str).any(|v| v.to_ascii_lowercase().contains(&q)))
    };
    commands.into_iter().filter(|c| has(c, "id") || has(c, "label") || in_menu(c)).collect()
}

/// Dispatches one control request: commands, inspection, UI state, dialogs, editing, synthetic input, open/save/quit and screenshots. Unknown methods (and unknown command ids) return an error. Immediate answers request a repaint; `ui.screenshot` is admitted asynchronously instead of being answered here.
pub fn handle(app: &mut SheetApp, ctx: &egui::Context, method: &str, p: &Json) -> Outcome {
    let s = |k: &str| p.get(k).and_then(Json::as_str);
    let f = |k: &str| p.get(k).and_then(Json::as_f64).unwrap_or(0.0) as f32;
    let out = match method {
        "engine.execute" | "command" | "ui.menu.invoke" => {
            let Some(id) = s("command").or(s("id")) else { return err("missing `command`") };
            let params = p.get("params").cloned().unwrap_or(json!({}));
            let target = match gridcraft_engine::Target::from_json(p) {
                Ok(t) => t,
                Err(e) => return err(e),
            };
            wrap(run_in(app, target, id, if params.is_null() { json!({}) } else { params }))
        }
        "engine.commands" => {
            let mut v: Vec<Json> = app.session.commands().into_iter().map(|c| serde_json::to_value(c).unwrap_or_default()).collect();
            let language_params = format!("{{language: {}}} (alias: code)", crate::i18n::Language::code_list("|"));
            for (id, label, params) in [
                ("ui.ribbonTab", "Ribbon Tab", ""),
                ("app.checkForUpdates", "Check for Updates…", ""),
                (
                    "data.fromClipboard",
                    "From Clipboard",
                    "{delimiter?, at?} → as data.fromTextCsv {text, delimiter?, at?} with the text on the system clipboard: into a new sheet, or at the cell `at`",
                ),
                ("view.collapseRibbon", "Collapse Ribbon", ""),
                (
                    "view.expandFormulaBar",
                    "Expand Formula Bar",
                    "{on?: bool} (toggles without it) → {on}; {lines: int} sets the expanded height (1 collapses) → {on, lines}",
                ),
                ("ui.pythonMode", "Python Mode", "{on?: bool} (toggles without it) → {on}; a refused start is an error"),
                ("view.darkMode", "Dark Mode", ""),
                ("view.theme", "Display Theme", ""),
                ("view.animations", "Animations", "{on?: bool} (toggles without it) → {on}"),
                ("options.autoComplete", "Enable AutoComplete for cell values", "{on?: bool} (toggles without it) → {on}"),
                ("options.highlightActiveRow", "Highlight the active cell's row", "{on?: bool} (toggles without it) → {on}"),
                (
                    "options.agents",
                    "Agents",
                    "{controlPort?: int, readRoot?: string, writeRoot?: string, whenAppClosed?: launch|headless|error} saves those settings → {settings, status, allowed, mcpFlag}",
                ),
                ("view.interfaceScale", "Interface Size", "{percent: 75–200 | \"auto\"} (100 = auto; clamped)"),
                ("ui.window.minimize", "Minimize Window", ""),
                ("ui.window.maximize", "Maximize Window", "{on: bool}"),
                ("ui.window.close", "Close Window", ""),
                ("ui.window.beginResize", "Resize Window", "{direction: north|south|east|west|northeast|northwest|southeast|southwest}"),
                ("ui.dialog", "Open Dialog", ""),
                (
                    "ui.selectionMode",
                    "Extend or Add to Selection",
                    "{mode?: \"extend\" (F8) | \"add\" (Shift+F8) | \"off\"} → {mode}; {} reports the mode",
                ),
                ("ui.backstage", "File (Backstage view)", "{page?: home|new|open|info|saveAs|print|export|options|account|close}"),
                (
                    "ui.printSettings",
                    "Print Settings",
                    "{printer?: discovered name, copies?: 1..999, duplex?: printerDefault|off|longEdge|shortEdge|null, grayscale?: bool, refresh?: bool} → {printer,copies,duplex,grayscale,printers,ready,busy,discovering,status,detail}; {} inspects without submitting",
                ),
                (
                    "ui.printSubmit",
                    "Submit Print Job",
                    "existing file.print sheet/pagination params → {printing,bytes,pending}; submits without opening a dialog",
                ),
                ("app.language.set", "Interface Language", language_params.as_str()),
                ("app.language.english", "Interface Language: English", ""),
                ("app.language.japanese", "Interface Language: Japanese", ""),
            ] {
                v.push(json!({"id": id, "label": label, "params": params, "enabled": true, "ui": true}));
            }
            ok(Json::Array(filter_commands(v, s("search"))))
        }
        "engine.journal" => ok(json!(app.session.journal.iter().map(|(id, p)| json!({"command": id, "params": p})).collect::<Vec<_>>())),
        "document.inspect" | "sheet.read" | "cell.get" | "selection.stats" => wrap(direct(app, method, p, false)),
        "ui.inspect" => ok(inspect(app, ctx)),
        "ui.ribbon" => {
            app.ui.ribbon_tab = s("tab").unwrap_or("Home").to_string();
            app.ui.ribbon_collapsed = false;
            ok(Json::Null)
        }
        "ui.set" => {
            if let Some(v) = p.get("dark").and_then(Json::as_bool) {
                app.ui.dark = v;
                app.ui.system_theme = false;
            }
            if let Some(v) = p.get("formulaBar").and_then(Json::as_bool) {
                let _ = app.run("view.formulaBar", json!({"on": v}));
            }
            if let Some(v) = p.get("ribbonCollapsed").and_then(Json::as_bool) {
                app.ui.ribbon_collapsed = v;
            }
            if let Some(v) = p.get("animations").and_then(Json::as_bool) {
                app.ui.animations = v;
            }
            let mut out = serde_json::to_value(&app.ui).unwrap_or_default();
            if let Some(o) = out.as_object_mut() {
                o.insert("formulaBar".into(), json!(app.session.prefs.formula_bar));
            }
            ok(out)
        }
        "ui.dialog" => {
            app.open_dialog(s("name").unwrap_or(""), p.clone());
            ok(json!({"dialog": app.dialog.as_ref().map(|d| d.name.clone())}))
        }
        "ui.dialog.set" => match app.dialog.as_mut() {
            Some(d) => {
                let Some(field) = s("field") else { return err("missing `field`") };
                if field == "tab" {
                    d.tab = s("value").unwrap_or("").to_string();
                } else if field == "search" {
                    d.search = s("value").unwrap_or("").to_string();
                } else {
                    d.set_value(field, p.get("value").cloned().unwrap_or(Json::Null));
                }
                ok(json!(d.values))
            }
            None => err("no dialog is open"),
        },
        "ui.dialog.confirm" => match app.dialog.take() {
            Some(mut d) => match d.command {
                Some(cmd) => {
                    // References without a sheet name mean the sheet the dialog was opened on,
                    // as OK in the window has it: refused once that sheet is deleted, else shown
                    // again before the command runs.
                    if d.home_sheet_deleted(app) {
                        app.dialog = Some(d);
                        return err(crate::dialogs::SHEET_DELETED);
                    }
                    if let Err(e) = d.end_pick(app) {
                        // The dialog's sheet can't be shown again (a text-box draft on the picked
                        // sheet could not be saved): the command stays unrun, the dialog open.
                        app.dialog = Some(d);
                        return err(e);
                    }
                    let params = crate::dialogs::build_params(&d);
                    let home = app.ui_window();
                    #[cfg(not(target_arch = "wasm32"))]
                    let r = app.with_rendered_dialog(d.id, |app| app.run(cmd, params));
                    #[cfg(target_arch = "wasm32")]
                    let r = app.run(cmd, params);
                    if r.is_err() {
                        app.return_dialog(home, d);
                    } else {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            app.agent_dialog_roots.remove(&d.id);
                            if app.agent_dialog_seen.as_ref().is_some_and(|(id, _)| *id == d.id) {
                                app.agent_dialog_seen = None;
                            }
                        }
                    }
                    wrap(r)
                }
                None => {
                    app.dialog = Some(d);
                    err("this dialog has no OK command; drive it with its own commands")
                }
            },
            None => err("no dialog is open"),
        },
        "ui.dialog.cancel" => dialog_cancel(app),
        "ui.object.select" => select_object(app, p),
        "ui.message.dismiss" => {
            app.message = None;
            ok(Json::Null)
        }
        "ui.edit.begin" => {
            app.begin_edit(s("text").map(str::to_string), false);
            ok(Json::Null)
        }
        "ui.edit.text" => match app.editor.as_mut() {
            Some(e) => {
                e.text = s("text").unwrap_or("").to_string();
                e.caret = e.text.chars().count();
                e.update_list();
                ok(Json::Null)
            }
            None => err("not editing"),
        },
        "ui.edit.commit" => {
            let (dr, dc) = match s("move") {
                Some("right") => (0, 1),
                Some("up") => (-1, 0),
                Some("left") => (0, -1),
                Some("none") => (0, 0),
                _ => (1, 0),
            };
            if app.commit_edit(dr, dc, false, false) {
                ok(Json::Null)
            } else {
                err(app.message.clone().map(|m| m.1).unwrap_or_else(|| "could not commit".into()))
            }
        }
        "ui.edit.cancel" => {
            app.cancel_edit();
            ok(Json::Null)
        }
        "ui.key" => {
            let Some(k) = s("key").and_then(key_from) else { return err("unknown or missing `key`") };
            match push_key(app, k, modifiers(p)) {
                Ok(()) => ok(Json::Null),
                Err(e) => err(e),
            }
        }
        "ui.text" => {
            let text = s("text").unwrap_or("");
            // Check the borrowed payload first: do not make a second, potentially large copy
            // before the per-event bound is known to hold.
            if text.len() > MAX_SYNTHETIC_TEXT_BYTES {
                return err(format!("text input is {} bytes, over the {MAX_SYNTHETIC_TEXT_BYTES}-byte limit for one event", text.len()));
            }
            match push_text(app, text.to_string()) {
                Ok(()) => ok(Json::Null),
                Err(e) => err(e),
            }
        }
        "ui.move" => match push_move(app, egui::pos2(f("x"), f("y"))) {
            Ok(()) => ok(Json::Null),
            Err(e) => err(e),
        },
        "ui.click" => {
            let button = if s("button") == Some("right") { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
            let count = p.get("count").and_then(Json::as_u64).unwrap_or(1).min(u64::from(u32::MAX)) as u32;
            match push_click(app, egui::pos2(f("x"), f("y")), button, count, modifiers(p)) {
                Ok(()) => ok(Json::Null),
                Err(e) => err(e),
            }
        }
        "ui.drag" => {
            let steps = p.get("steps").and_then(Json::as_u64).unwrap_or(8).min(u64::from(u32::MAX)) as usize;
            match push_drag(app, egui::pos2(f("x"), f("y")), egui::pos2(f("toX"), f("toY")), steps, modifiers(p)) {
                Ok(()) => ok(Json::Null),
                Err(e) => err(e),
            }
        }
        "ui.cell.click" => {
            let Some(c) = s("cell").and_then(CellRef::parse) else { return err("missing `cell`") };
            let Some(pos) = cell_center(app, c) else { return err("no grid yet") };
            let button = if s("button") == Some("right") { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
            let count = p.get("count").and_then(Json::as_u64).unwrap_or(1).min(u64::from(u32::MAX)) as u32;
            match push_click(app, pos, button, count, modifiers(p)) {
                Ok(()) => ok(json!({"x": pos.x, "y": pos.y})),
                Err(e) => err(e),
            }
        }
        "ui.cell.drag" => {
            let (Some(a), Some(b)) = (s("from").and_then(CellRef::parse), s("to").and_then(CellRef::parse)) else {
                return err("missing `from`/`to`");
            };
            let (Some(pa), Some(pb)) = (cell_center(app, a), cell_center(app, b)) else { return err("no grid yet") };
            match push_drag(app, pa, pb, 8, modifiers(p)) {
                Ok(()) => ok(Json::Null),
                Err(e) => err(e),
            }
        }
        "ui.resize" => {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(f("width").max(400.0), f("height").max(300.0))));
            ok(Json::Null)
        }
        "ui.focus" => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ok(Json::Null)
        }
        "ui.screenshot" => return Outcome::Screenshot { path: s("path").map(str::to_string) },
        "app.open" => {
            let Some(path) = s("path") else { return err("missing `path`") };
            // Not `open_path`: that asks for a missing password in a dialog, and programmatic
            // calls never open one. A password-protected workbook takes `password` instead.
            let r = app.run("file.open", json!({"path": path, "password": s("password")}));
            if let Ok(r) = &r {
                app.after_open(Some(path), r);
            }
            app.after_engine();
            match (r, app.message.take()) {
                (Err(e), _) => err(crate::clean_error(&e)),
                (Ok(_), Some((_, m))) => err(m),
                (Ok(_), None) => ok(json!({"title": app.session.active().map(|d| d.display_title())})),
            }
        }
        "app.save" => wrap(app.run("file.save", json!({"path": s("path")}))),
        "app.quit" => {
            // Programmatic calls never open dialogs: quitting from here doesn't ask about unsaved work.
            app.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ok(Json::Null)
        }
        // Anything else that names a command runs it.
        other if gridcraft_engine::find_command(other).is_some() => wrap(direct(app, other, p, true)),
        other => err(format!("unknown method `{other}`")),
    };
    ctx.request_repaint();
    out
}

/// Drains queued control requests, drops requests whose client stopped waiting, handles immediate outcomes and admits screenshots, then requests a repaint while synthetic input remains.
pub fn poll(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(rx) = app.control_rx.take() else { return };
    while let Ok(req) = rx.try_recv() {
        // A request whose sender stopped waiting is dropped unrun: running it would apply a
        // command the client was told had failed, and its reply would go nowhere (#1914).
        if !req.take() {
            continue;
        }
        let outcome = handle(app, ctx, &req.method, &req.params);
        match outcome {
            Outcome::Done(v) => {
                let _ = req.reply.send(v);
            }
            Outcome::Screenshot { path } => admit(app, ctx, path, req.reply, None),
        }
    }
    app.control_rx = Some(rx);
    if !app.synthetic.is_empty() {
        ctx.request_repaint();
    }
}

/// Runs the requests agents sent through the ArtCraft Launcher's switch (`crate::agents`): the same
/// methods as the `--control` channel, with file commands confined to the agent folders. A
/// screenshot is written only inside the write folder.
#[cfg(not(target_arch = "wasm32"))]
pub fn poll_agents(app: &mut SheetApp, ctx: &egui::Context) {
    use gridcraft_engine::file_access;
    let Some(agents) = app.agents.as_mut() else { return };
    agents.sync(&craft_ui::runtime::windows::WindowHost::of(ctx));
    // What the agent's queued input changed in the frames since the last look is the agent's too,
    // and so is a cell draft it left open: committed later by anyone, it is still the agent's edit.
    if let Some(roots) = app.agent_input.clone() {
        let seen = std::mem::take(&mut app.agent_seen);
        mark_agent_changes(app, &seen, &roots);
        if let Some(model_before) = app.agent_model_seen {
            mark_model_changes(app, model_before, &roots);
            app.agent_model_seen = Some(app.session.dax_model_revision());
        }
        // Text the agent typed can change the open dialog's fields (an overlay's formula) without
        // touching the workbook or model revision; that dialog's commit is still the agent's.
        if let Some((id, values)) = app.dialog.as_ref().map(|dialog| (dialog.id, dialog.values.clone())) {
            let changed = match &mut app.agent_dialog_seen {
                Some((seen_id, seen_values)) if *seen_id == id => {
                    let changed = *seen_values != values;
                    *seen_values = values;
                    changed
                }
                _ => {
                    app.agent_dialog_seen = Some((id, values));
                    false
                }
            };
            if changed {
                app.agent_dialog_roots.insert(id, roots.clone());
            }
        } else {
            app.agent_dialog_seen = None;
        }
        // Placements the input changed in the model PivotTable pane are the agent's too: the
        // person's later Apply commits them and must stay confined to the agent's write roots.
        let window = app.ui_window();
        let pane = model_pivot_pane::draft_token(ctx, window);
        if pane_draft_changed(app.agent_pane_seen, window, pane) {
            model_pivot_pane::mark_draft_agent_roots(ctx, window, roots.clone());
        }
        app.agent_pane_seen = Some((window, pane));
        // Only a draft the input opened or changed is the agent's; a pointer move over the person's
        // open draft leaves it theirs.
        let draft = app.editor.as_ref().map(|e| e.text.clone());
        if draft.is_some() && draft != app.agent_seen_draft && app.agent_draft.is_none() {
            app.agent_draft = Some((roots, workbooks(app)));
        }
        app.agent_seen_draft = draft;
    }
    if let Some((roots, before)) = app.agent_draft.take() {
        if app.editor.is_some() {
            app.agent_draft = Some((roots, before));
        } else {
            mark_agent_changes(app, &before, &roots);
        }
    }
    // The agent's queued input has been applied: the frames that follow are the person's again,
    // and the workbook snapshots kept to compare against are let go.
    if app.synthetic.is_empty() && !app.synthetic_pending {
        app.agent_input = None;
        app.agent_seen.clear();
        app.agent_model_seen = None;
        app.agent_seen_draft = None;
        app.agent_dialog_seen = None;
        app.agent_pane_seen = None;
    }
    while let Some((req, roots)) = app.agents.as_mut().and_then(crate::agents::Agents::next_request) {
        if req.method == crate::agents::FOLDERS_METHOD {
            let _ = req.reply.send(json!({"ok": true, "result": crate::agents::folders_answer(&roots)}));
            continue;
        }
        let queued = app.synthetic.len();
        let before = workbooks(app);
        let model_before = app.session.dax_model_revision();
        let draft_before = app.editor.as_ref().map(|e| e.text.clone());
        let dialog_before = app.dialog.as_ref().map(|dialog| (dialog.id, dialog.values.clone()));
        let outcome = file_access::confine(Some(&roots), || handle(app, ctx, &req.method, &req.params));
        mark_agent_changes(app, &before, &roots);
        mark_model_changes(app, model_before, &roots);
        // Ownership follows a request that actually changed the open dialog's values: a refused
        // request (or one leaving them as they were) changed nothing the person could commit.
        let dialog_changed = matches!(&outcome, Outcome::Done(v) if v.get("ok").and_then(Json::as_bool) == Some(true))
            && app
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog_before.as_ref().is_some_and(|(id, values)| *id == dialog.id && *values != dialog.values));
        if req.method == "ui.dialog.set"
            && dialog_changed
            && let Some(dialog) = &app.dialog
        {
            app.agent_dialog_roots.insert(dialog.id, roots.clone());
        }
        app.sync_model_attribution();
        // A cell draft this request opened or changed (`ui.edit.begin`, `ui.edit.text`) is the
        // agent's, whoever commits it later. A draft the person opened stays theirs until an agent
        // request really changes it; a refused one leaves it as it was.
        let draft_after = app.editor.as_ref().map(|e| e.text.clone());
        if app.agent_draft.is_none() && draft_after.is_some() && draft_after != draft_before {
            app.agent_draft = Some((roots.clone(), before));
        }
        // Input an agent queued is applied in later passes, outside this call: those passes run
        // with the agent folders too (`SheetApp::agent_input`), so a key or click the agent sends
        // can't save outside them or change the agent settings.
        if app.synthetic.len() > queued {
            if app.agent_input.is_none() {
                app.agent_seen_draft = app.editor.as_ref().map(|e| e.text.clone());
                let window = app.ui_window();
                app.agent_pane_seen = Some((window, model_pivot_pane::draft_token(ctx, window)));
            }
            if app.agent_dialog_seen.is_none() {
                app.agent_dialog_seen = app.dialog.as_ref().map(|dialog| (dialog.id, dialog.values.clone()));
            }
            app.agent_input = Some(roots.clone());
            app.agent_seen = workbooks(app);
            app.agent_model_seen = Some(app.session.dax_model_revision());
        }
        match outcome {
            Outcome::Done(v) => {
                let _ = req.reply.send(v);
            }
            Outcome::Screenshot { path } => match path.as_deref().map(|p| roots.check(p, file_access::Access::Write)) {
                Some(Err(e)) => {
                    let _ = req.reply.send(json!({"ok": false, "error": e}));
                }
                _ => admit(app, ctx, path, req.reply, Some(roots.clone())),
            },
        }
    }
    if !app.synthetic.is_empty() {
        ctx.request_repaint();
    }
}

/// Each open workbook by document uid, to see later which ones changed.
#[cfg(not(target_arch = "wasm32"))]
fn workbooks(app: &SheetApp) -> Vec<(u64, std::sync::Arc<gridcraft_engine::model::Workbook>)> {
    app.session.documents().iter().map(|d| (d.uid, d.wb.clone())).collect()
}

/// Workbooks that changed since `before` are an agent's changes: AutoSave writes them only inside
/// `roots` until they are saved (`SheetApp::agent_changed`). While queued agent input remains, the
/// current state is kept for the next look.
#[cfg(not(target_arch = "wasm32"))]
fn mark_agent_changes(
    app: &mut SheetApp,
    before: &[(u64, std::sync::Arc<gridcraft_engine::model::Workbook>)],
    roots: &std::sync::Arc<gridcraft_engine::file_access::AutomationRoots>,
) {
    for d in app.session.documents() {
        let unchanged = before.iter().any(|(uid, wb)| *uid == d.uid && std::sync::Arc::ptr_eq(wb, &d.wb));
        if !unchanged && d.is_dirty() {
            app.agent_changed.insert(d.uid, roots.clone());
        }
    }
    if app.agent_input.is_some() {
        app.agent_seen = workbooks(app);
    }
}

/// Marks the bound document when an agent request changed the session's data model, even though
/// the workbook itself is unchanged until a later PivotTable Apply publishes those measures.
#[cfg(not(target_arch = "wasm32"))]
fn mark_model_changes(app: &mut SheetApp, before_revision: u64, roots: &std::sync::Arc<gridcraft_engine::file_access::AutomationRoots>) {
    let revision = app.session.dax_model_revision();
    if revision == before_revision {
        return;
    }
    let generation = app.session.dax_model_generation();
    if let Some(uid) = app.session.dax_model_binding
        && app.session.documents().iter().any(|d| d.uid == uid)
    {
        app.add_model_scope(uid, roots.clone());
        app.agent_model_changed.insert(uid, crate::AgentModelEdit { generation, revision });
        app.agent_model_pending = None;
    } else {
        app.agent_model_pending = Some(crate::AgentModelPending { roots: roots.clone(), generation, revision });
    }
}

/// Whether a pane draft changed since the baseline the agent's queued input started from.
///
/// The baseline belongs to the window it was taken in: after the active window changed, another
/// window's draft is not a change the input made, so it stays the person's.
#[cfg(not(target_arch = "wasm32"))]
fn pane_draft_changed(seen: Option<(Option<u64>, u64)>, window: Option<u64>, token: u64) -> bool {
    matches!(seen, Some((seen_window, seen_token)) if seen_window == window && seen_token != token)
}

/// The fingerprints a document can still be restored to: its current kept parts and those of
/// every undo and redo entry. They are computed once per document, so every publication of that
/// document is checked against the same set instead of rehashing the history each time.
#[cfg(not(target_arch = "wasm32"))]
fn workbook_restorable_fingerprints(doc: &gridcraft_engine::DocState) -> std::collections::BTreeSet<u64> {
    let mut fingerprints = std::collections::BTreeSet::new();
    fingerprints.insert(workbook_preserved_fingerprint(&doc.wb));
    for entry in doc.undo.iter().chain(doc.redo.iter()) {
        fingerprints.insert(workbook_preserved_fingerprint(&entry.wb));
    }
    fingerprints
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn workbook_preserved_fingerprint(wb: &gridcraft_engine::model::Workbook) -> u64 {
    use std::hash::{Hash, Hasher};
    fn hash_rels(rels: &[gridcraft_engine::model::PreservedRel], hasher: &mut impl Hasher) {
        for rel in rels {
            rel.id.hash(hasher);
            rel.rel_type.hash(hasher);
            rel.target.hash(hasher);
            rel.external.hash(hasher);
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for preserved in wb.preserved.as_deref().into_iter().chain(wb.sheets.iter().filter_map(|sheet| sheet.preserved.as_deref())) {
        hash_rels(&preserved.package_rels, &mut hasher);
        hash_rels(&preserved.rels, &mut hasher);
        for part in &preserved.parts {
            part.name.to_ascii_lowercase().hash(&mut hasher);
            part.content_type.hash(&mut hasher);
            part.data.hash(&mut hasher);
            hash_rels(&part.rels, &mut hasher);
        }
        for element in &preserved.elements {
            element.slot.hash(&mut hasher);
            element.xml.hash(&mut hasher);
        }
        if let Some(vml) = &preserved.vml {
            vml.name.to_ascii_lowercase().hash(&mut hasher);
            vml.data.hash(&mut hasher);
            hash_rels(&vml.rels, &mut hasher);
        }
        for sheet in &preserved.sheets {
            sheet.name.hash(&mut hasher);
            sheet.rel_id.hash(&mut hasher);
            sheet.before.hash(&mut hasher);
            sheet.sheet_id.hash(&mut hasher);
        }
    }
    hasher.finish()
}

#[cfg(not(target_arch = "wasm32"))]
impl SheetApp {
    /// Keeps `roots` among the model write restrictions of `uid`: a later writer adds its scope
    /// to the restrictions already kept instead of replacing them.
    pub(crate) fn add_model_scope(&mut self, uid: u64, roots: crate::AgentRoots) {
        crate::merge_scope(self.agent_model_roots.entry(uid).or_default(), &roots);
    }

    /// Records a publication of `uid`: every publication whose fingerprint stays reachable keeps
    /// its marker beside the earlier ones, so releasing one never releases another's confinement.
    pub(crate) fn add_model_publication(&mut self, uid: u64, publication: crate::AgentModelPublication) {
        let list = self.agent_model_published.entry(uid).or_default();
        match list.iter_mut().find(|existing| existing.fingerprint == publication.fingerprint) {
            Some(existing) => existing.revision = publication.revision,
            None => list.push(publication),
        }
    }

    /// Transfers a pending unbound-model attribution to the document that just bound it and drops
    /// bound attribution whose model generation was replaced, keeping workbook roots that still
    /// belong to unsaved workbook changes. An edit whose generation a rollback restored to the
    /// advanced generation stays attributed under that generation.
    pub(crate) fn sync_model_attribution(&mut self) {
        let generation = self.session.dax_model_generation();
        let restored_from = self.session.dax_model_restored_from;
        for edit in self.agent_model_changed.values_mut() {
            if edit.generation != generation && Some(edit.generation) == restored_from {
                edit.generation = generation;
            }
        }
        if let Some(pending) = self.agent_model_pending.as_mut()
            && pending.generation != generation
            && Some(pending.generation) == restored_from
        {
            pending.generation = generation;
        }
        if let Some(pending) = self.agent_model_pending.clone() {
            if pending.generation != generation {
                self.agent_model_pending = None;
            } else if let Some(uid) = self.session.dax_model_binding
                && self.session.documents().iter().any(|d| d.uid == uid)
            {
                self.add_model_scope(uid, pending.roots);
                self.agent_model_changed.insert(uid, crate::AgentModelEdit { generation, revision: pending.revision });
                self.agent_model_pending = None;
            }
        }
        let stale: Vec<u64> =
            self.agent_model_changed.iter().filter_map(|(&uid, &edited)| (edited.generation != generation).then_some(uid)).collect();
        for uid in stale {
            self.agent_model_changed.remove(&uid);
        }
        // A published model state that Undo left in history can still be restored by Redo; keep
        // its write roots while it is restorable, independently of unpublished edits to the
        // replaced model, and release them once history can no longer reach it.
        self.revalidate_model_attribution();
    }

    /// Drops the published-model markers whose workbook is no longer the current state or
    /// restorable from undo/redo history, and keeps `agent_model_roots` only while a model
    /// attribution remains. Direct workbook confinement in `agent_changed` is untouched.
    pub(crate) fn revalidate_model_attribution(&mut self) {
        let signature: Vec<crate::AttributionState> = self
            .session
            .documents()
            .iter()
            .map(|doc| crate::AttributionState {
                uid: doc.uid,
                revision: doc.revision,
                undo: doc.undo.len(),
                redo: doc.redo.len(),
                generation: self.session.dax_model_generation(),
            })
            .collect();
        if self.attribution_revalidated.as_ref() == Some(&signature) {
            return;
        }
        let mut stale: Vec<(u64, u64)> = Vec::new();
        for (&uid, list) in &self.agent_model_published {
            let reachable = self.session.documents().iter().find(|d| d.uid == uid).map(workbook_restorable_fingerprints);
            for publication in list {
                if !reachable.as_ref().is_some_and(|fingerprints| fingerprints.contains(&publication.fingerprint)) {
                    stale.push((uid, publication.fingerprint));
                }
            }
        }
        for (uid, fingerprint) in stale {
            if let Some(list) = self.agent_model_published.get_mut(&uid) {
                list.retain(|publication| publication.fingerprint != fingerprint);
                if list.is_empty() {
                    self.agent_model_published.remove(&uid);
                }
            }
        }
        let session = &self.session;
        let model_changed = &self.agent_model_changed;
        let published = &self.agent_model_published;
        self.agent_model_roots
            .retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid) && (model_changed.contains_key(uid) || published.contains_key(uid)));
        self.attribution_revalidated = Some(signature);
    }

    /// Releases agent ownership once the saved workbook actually contains the published model
    /// edits, rather than merely being clean after a Save that followed an Undo. Only model edits
    /// the saved publication's revision covers are released: a later unpublished agent edit keeps
    /// its ownership and write roots, and other publications keep their own markers.
    pub(crate) fn release_saved_model_attribution(&mut self) {
        let saved: Vec<(u64, u64, u64)> = self
            .agent_model_published
            .iter()
            .flat_map(|(&uid, list)| {
                let doc = self.session.documents().iter().find(|d| d.uid == uid);
                let clean = doc.is_some_and(|doc| !doc.is_dirty());
                let fingerprint = doc.map(|doc| workbook_preserved_fingerprint(&doc.wb));
                list.iter()
                    .filter(move |publication| clean && fingerprint == Some(publication.fingerprint))
                    .map(move |publication| (uid, publication.fingerprint, publication.revision))
            })
            .collect();
        let generation = self.session.dax_model_generation();
        let mut published_revision: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
        for (uid, fingerprint, revision) in saved {
            if let Some(list) = self.agent_model_published.get_mut(&uid) {
                list.retain(|publication| publication.fingerprint != fingerprint);
                if list.is_empty() {
                    self.agent_model_published.remove(&uid);
                }
            }
            let kept = published_revision.entry(uid).or_insert(revision);
            *kept = (*kept).max(revision);
            self.agent_changed.remove(&uid);
        }
        for (uid, covered) in published_revision {
            // The saved publication covered the model edits up to its revision: they are in the
            // file now, so they no longer need the agent's confinement, even when an older
            // publication is still reachable from history.
            let later_unpublished = self.agent_model_changed.get(&uid).is_some_and(|edit| edit.generation == generation && edit.revision > covered);
            if !later_unpublished {
                self.agent_model_changed.remove(&uid);
            }
            // The write roots stay while a reachable publication still needs them, or a later
            // unpublished edit does.
            if !later_unpublished && !self.agent_model_published.contains_key(&uid) {
                self.agent_model_roots.remove(&uid);
            }
        }
        self.revalidate_model_attribution();
        let session = &self.session;
        self.agent_changed.retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid && d.is_dirty()));
    }
}

/// Put the request token on every screenshot reply (success, rejection, timeout), so a client can
/// correlate an asynchronous capture even when the reply order differs from the request order.
fn with_token(mut reply: Json, token: u64) -> Json {
    if let Some(object) = reply.as_object_mut() {
        object.insert("request".into(), json!(token));
    }
    reply
}

/// Returns the next screenshot token, wrapping and skipping zero.
fn next_token(app: &mut SheetApp) -> u64 {
    let mut token = app.shots.token.wrapping_add(1);
    if token == 0 {
        token = 1;
    }
    app.shots.token = token;
    token
}

/// Admit one screenshot request against the count and byte budgets **before** any capture is
/// issued. A rejected request gets one error reply and never evicts an earlier request.
/// Queues a screenshot. `roots` are an agent's folders: its PNG is written through them when the
/// capture completes, not by reopening the path (`save_image`).
fn admit(
    app: &mut SheetApp,
    ctx: &egui::Context,
    path: Option<String>,
    reply: Sender<ControlResponse>,
    roots: Option<std::sync::Arc<gridcraft_engine::file_access::AutomationRoots>>,
) {
    let token = next_token(app);
    let geometry = current_capture_geometry(app, ctx);
    let expected = geometry.expected_size();
    let base64 = path.is_none();
    // A minimized or not-yet-laid-out window has no size: reserve the largest image the
    // per-image limit allows and keep the request queued. Issuance waits for a real size, and the
    // deadline reports a timeout if none arrives.
    let bytes = match expected {
        Some(size) => {
            let Some(bytes) = geometry.retained_bytes() else {
                reject_shot(reply, token, "screenshot failed: the window size overflows the screenshot budget");
                return;
            };
            if bytes > SCREENSHOT_MAX_IMAGE_BYTES {
                reject_shot(
                    reply,
                    token,
                    format!(
                        "screenshot budget exceeded: {bytes} bytes for one {}×{} image, over the {SCREENSHOT_MAX_IMAGE_BYTES}-byte per-image limit",
                        size[0], size[1]
                    ),
                );
                return;
            }
            if let Err(message) = check_encoding_budget(size, base64) {
                reject_shot(reply, token, message);
                return;
            }
            bytes
        }
        None => UNKNOWN_CAPTURE_BYTES,
    };
    if app.shots.requests.len() >= SCREENSHOT_MAX_REQUESTS {
        reject_shot(
            reply,
            token,
            format!("screenshot budget exceeded: {} requests are already outstanding (limit {SCREENSHOT_MAX_REQUESTS})", app.shots.requests.len()),
        );
        return;
    }
    let reserved = app.shots.reserved().saturating_add(bytes);
    if reserved > SCREENSHOT_MAX_AGGREGATE_BYTES {
        reject_shot(
            reply,
            token,
            format!(
                "screenshot budget exceeded: {reserved} bytes reserved by outstanding requests, over the {SCREENSHOT_MAX_AGGREGATE_BYTES}-byte aggregate limit"
            ),
        );
        return;
    }
    if let Some(size) = expected
        && let Err(message) = check_peak_budget(reserved, size, base64)
    {
        reject_shot(reply, token, message);
        return;
    }
    let now = crate::monotonic_ms();
    let document = app.session.active().map(|d| d.uid);
    let epoch = note_capture_geometry(app, geometry);
    app.shots.requests.push(Shot {
        token,
        path,
        roots,
        reply,
        deadline: now + 8000.0,
        ready_at: now + 100.0,
        frames: 0,
        settle_pass: None,
        issued: false,
        retries: 0,
        geometry,
        viewport_id: geometry.viewport_id,
        document,
        epoch,
        expected,
        bytes,
        // Issued only from `ui`, so the slot is created there against the geometry in force.
        slot: None,
    });
    // A queued request with a capturable size has not issued a paint-requesting command yet;
    // `logic` keeps asking for hidden paints until `issue_screenshots` runs. A size-less request
    // asks for none (see `Shots::needs_hidden_paint`).
    ctx.request_repaint();
}

/// Builds the standard token-carrying timeout reply for a screenshot request.
fn timeout_reply(message: &str, token: u64) -> Json {
    json!({"ok": false, "error": message, "request": token})
}

#[cfg(test)]
mod tests;
