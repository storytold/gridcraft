//! `window.gridcraft`: the page command API (`craft-web-api`, storytold/craft-libs#413) over the
//! app's own control channel, the one the desktop control server drives (`docs/control-protocol.md`).
//!
//! The crate owns the JavaScript side (`request`, `execute`, `commands`, `docInspect`, `uiInspect`,
//! `screenshot`, as promises with a timeout). This module is GridCraft's part: a [`Request`] that
//! queues a [`ControlRequest`] for the next frame, or drains the queue itself in a hidden tab.
//! A call the page gave up on is released ([`Pending`]), so the app skips it if it has not
//! started it, instead of applying a command the page was told had failed.

use std::sync::Arc;
use std::sync::atomic::AtomicU8;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use gridcraft_ui_egui::ControlRequest;
use serde_json::{Value, json};

/// How often a waiting call looks for the app's reply, in milliseconds (about a frame).
#[cfg(target_arch = "wasm32")]
const POLL_MS: i32 = 16;

/// A queued control request whose reply has not arrived. Dropping it before the reply (the page's
/// timeout fired, or the call was abandoned) releases the request: the app skips it if it has not started it (one it has taken still finishes).
struct Pending {
    reply: Receiver<Value>,
    state: Arc<AtomicU8>,
    answered: bool,
}

impl Pending {
    fn enqueue(queue: &Sender<ControlRequest>, method: impl Into<String>, params: Value) -> Option<Self> {
        let (control, reply) = ControlRequest::new(method, params);
        let state = control.state.clone();
        queue.send(control).ok()?;
        Some(Self { reply, state, answered: false })
    }

    /// Hidden tabs can lose both animation frames and timely timers. Drain before the first
    /// sleep, and recheck on retry in case the tab was hidden with a call already in flight.
    /// A screenshot already taken by the app still needs its deadline serviced until it
    /// gets a reply, even if no frame or other command arrives.
    fn poll_page(&mut self, hidden: bool, drain: impl FnOnce()) -> Option<Value> {
        let reply = self.poll();
        if hidden && reply.is_none() {
            drain();
            return self.poll();
        }
        reply
    }

    /// `Some` once the app has answered or gone away; `None` while the request is still waiting.
    fn poll(&mut self) -> Option<Value> {
        match self.reply.try_recv() {
            Ok(reply) => {
                self.answered = true;
                Some(reply)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.answered = true;
                Some(json!({"ok": false, "error": "the app dropped the request"}))
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.answered {
            ControlRequest::abandon(&self.state);
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::install;

#[cfg(target_arch = "wasm32")]
mod web {
    use std::rc::Rc;
    use std::sync::mpsc::channel;

    use craft_web_api::methods::Methods;
    use craft_web_api::page::{PageApi, Request};
    use gridcraft_ui_egui::{ControlRequest, SheetApp};
    use serde_json::json;
    use wasm_bindgen_futures::JsFuture;

    use super::{POLL_MS, Pending};

    /// The app id in `window.<app>`.
    const APP: &str = "gridcraft";

    /// Give the app its control queue and put `window.gridcraft` on the page. An existing
    /// `window.gridcraft` keeps the functions it already has.
    pub fn install(app: &mut SheetApp, ctx: egui::Context, drain: impl Fn(&egui::Context) + Clone + 'static) {
        let (queue, requests) = channel::<ControlRequest>();
        app.control_rx = Some(requests);
        let request: Request = Rc::new(move |method, params| {
            let Some(mut pending) = Pending::enqueue(&queue, method, params) else {
                return Box::pin(async { json!({"ok": false, "error": "the app is not running"}) });
            };
            ctx.request_repaint();
            let ctx = ctx.clone();
            let drain = drain.clone();
            Box::pin(async move {
                loop {
                    let hidden = web_sys::window().and_then(|w| w.document()).is_some_and(|d| d.hidden());
                    if let Some(reply) = pending.poll_page(hidden, || drain(&ctx)) {
                        return reply;
                    }
                    sleep(POLL_MS).await;
                }
            })
        });
        if let Err(e) = Rc::new(PageApi::new(APP, Methods::default(), request)).install() {
            log::warn!("couldn't install window.{APP}: {e:?}");
        }
    }

    async fn sleep(ms: i32) {
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            if let Some(window) = web_sys::window() {
                let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
            }
        });
        let _ = JsFuture::from(promise).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use gridcraft_engine::Session;
    use gridcraft_ui_egui::{SheetApp, control};

    use super::*;

    /// `ControlRequest`'s `state` values (`gridcraft_ui_egui::control`): the app has started it, or its
    /// sender gave up.
    const TAKEN: u8 = 1;
    const ABANDONED: u8 = 2;

    fn pending() -> (Pending, ControlRequest) {
        let (control, reply) = ControlRequest::new("document.inspect", json!({}));
        (Pending { reply, state: control.state.clone(), answered: false }, control)
    }

    #[test]
    fn hidden_calls_drain_the_ordered_queue_without_a_frame() -> Result<(), &'static str> {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        let ctx = egui::Context::default();
        let (queue, requests) = std::sync::mpsc::channel();
        app.control_rx = Some(requests);
        let mut poll = |call: &mut Pending, hidden| call.poll_page(hidden, || assert!(control::poll_hidden_tab(&mut app, &ctx)));
        let write =
            |input: &str| Pending::enqueue(&queue, "engine.execute", json!({"command": "cell.set", "params": {"cell": "A1", "input": input}}));

        let mut edit = write("first").ok_or("edit not queued")?;
        assert_eq!(poll(&mut edit, false), None, "visible calls wait for the frame");
        let mut hidden_edit = write("second").ok_or("hidden edit not queued")?;
        assert_eq!(poll(&mut hidden_edit, true).ok_or("edit waited for a frame")?["ok"], true);
        assert_eq!(poll(&mut edit, true).ok_or("missing first edit reply")?["ok"], true);

        drop(write("abandoned").ok_or("last edit not queued")?);
        let mut read = Pending::enqueue(&queue, "sheet.read", json!({"range": "A1"})).ok_or("read not queued")?;
        let reply = poll(&mut read, true).ok_or("read waited for a frame")?;
        assert_eq!(reply["result"]["values"], json!([["second"]]));

        let mut inspect = Pending::enqueue(&queue, "document.inspect", json!({})).ok_or("inspect not queued")?;
        assert_eq!(poll(&mut inspect, true).ok_or("inspect waited for a frame")?["result"]["dirty"], true);
        Ok(())
    }

    #[test]
    fn hidden_input_cannot_follow_a_workbook_switch_into_the_next_frame() -> Result<(), &'static str> {
        let mut session = Session::new();
        session.new_workbook();
        session.new_workbook();
        assert_ne!(session.active_index(), 0);
        let mut app = SheetApp::new(session, Default::default());
        let ctx = egui::Context::default();
        let (queue, requests) = std::sync::mpsc::channel();
        app.control_rx = Some(requests);
        let send = |method: &str, params| Pending::enqueue(&queue, method, params).ok_or("queue closed");

        // The tab hides before the next frame. A later command drains the same queue.
        let mut delete = send("ui.key", json!({"key": "Delete"}))?;
        assert_eq!(delete.poll_page(false, || panic!("a visible call waits for its frame")), None);
        let click = send("ui.click", json!({"x": 20, "y": 30}))?;
        let mut switch = send("window.activate", json!({"index": 0}))?;
        let reply = switch.poll_page(true, || assert!(control::poll_hidden_tab(&mut app, &ctx))).ok_or("switch waited for a frame")?;
        assert_eq!(reply["ok"], true);
        assert_eq!(app.session.active_index(), 0);
        for mut input in [delete, click] {
            let reply = input.poll().ok_or("missing input reply")?;
            assert_eq!(reply["ok"], false);
            assert!(reply["error"].as_str().is_some_and(|e| e.contains("hidden tab")), "{reply}");
        }
        let mut raw = egui::RawInput::default();
        app.raw_input_hook(&ctx, &mut raw);
        assert!(raw.events.is_empty(), "no input should reach the newly active workbook");

        let mut visible = send("ui.key", json!({"key": "Delete"}))?;
        control::poll(&mut app, &ctx);
        assert_eq!(visible.poll().ok_or("missing visible reply")?["ok"], true);
        // The tab hides after acceptance but before the key reaches the UI.
        let mut overtake = send("window.activate", json!({"index": 1}))?;
        let refused = overtake.poll_page(true, || assert!(!control::poll_hidden_tab(&mut app, &ctx))).ok_or("missing switch reply")?;
        assert_eq!(refused["ok"], false);
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("retry")), "{refused}");
        assert_eq!(app.session.active_index(), 0, "the acknowledged key must keep its target");
        app.raw_input_hook(&ctx, &mut raw);
        assert!(raw.events.iter().any(|event| matches!(event, egui::Event::Key { key: egui::Key::Delete, pressed: true, .. })));
        Ok(())
    }

    #[test]
    fn a_taken_screenshot_still_checks_its_deadline_while_hidden() -> Result<(), &'static str> {
        let (queue, requests) = std::sync::mpsc::channel();
        let mut shot = Pending::enqueue(&queue, "ui.screenshot", json!({})).ok_or("queue closed")?;
        let request = requests.try_recv().map_err(|_| "missing screenshot")?;
        assert!(request.take());
        // No subsequent command or frame wakes the app. The next hidden poll must do so.
        let reply = shot.poll_page(true, || {
            request.reply.send(json!({"ok": false, "error": "screenshot timeout"})).unwrap();
        });
        assert_eq!(reply.ok_or("deadline not serviced")?["error"], "screenshot timeout");
        Ok(())
    }

    #[test]
    fn a_call_the_page_gave_up_on_is_released_so_the_app_skips_it() {
        let (waiting, control) = pending();
        drop(waiting);
        assert_eq!(control.state.load(Ordering::SeqCst), ABANDONED);
        assert!(!control.take(), "the app must not run a request the page was told had failed");
    }

    #[test]
    fn an_answered_call_is_not_released() {
        let (mut waiting, control) = pending();
        assert!(control.take());
        control.reply.send(json!({"ok": true, "result": 1})).unwrap_or_default();
        assert_eq!(waiting.poll(), Some(json!({"ok": true, "result": 1})));
        drop(waiting);
        assert_eq!(control.state.load(Ordering::SeqCst), TAKEN);
    }

    #[test]
    fn a_request_the_app_never_runs_waits_until_it_is_dropped() {
        let (mut waiting, control) = pending();
        assert_eq!(waiting.poll(), None);
        drop(control);
        assert_eq!(waiting.poll().and_then(|r| r["ok"].as_bool()), Some(false), "the app went away");
    }
}
