//! Protocol 1.2: document events. A plugin that declares `"events": ["documentSaved", …]` in its
//! manifest gets `events/documentSaved` (and the others) after the event happened.
//!
//! Events are notifications, sent from a worker thread in the order they happened: the save, the
//! open or the close they report has already finished, and a slow or failing plugin never holds
//! it up. What the plugins answer (a message, an error) is queued for the app to show
//! ([`take_outcomes`]). During an event a plugin may log and show messages, but `host/sync`
//! (and the workbook's VBA project) are refused with `AccessDenied`.

use std::time::Duration;

use serde_json::{Value as Json, json};

use crate::HostError;

pub const DOCUMENT_OPENED: &str = "documentOpened";
pub const DOCUMENT_SAVED: &str = "documentSaved";
pub const DOCUMENT_CLOSED: &str = "documentClosed";
/// The events a manifest may declare.
pub const EVENTS: &[&str] = &[DOCUMENT_OPENED, DOCUMENT_SAVED, DOCUMENT_CLOSED];
/// Outcomes kept for the app to pick up (a headless host never takes them).
const MAX_OUTCOMES: usize = 100;

/// How long a plugin may take over an event: 30 s, 5 s for `documentClosed` (the app may be
/// quitting).
pub fn timeout(event: &str) -> Duration {
    if event == DOCUMENT_CLOSED { Duration::from_secs(5) } else { Duration::from_secs(30) }
}

/// What came of sending an event to one plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutcomeKind {
    /// The plugin answered `{"message": …}`: shown in the status bar.
    Message,
    /// The plugin answered with an error (or timed out, or exited): shown as an error notice.
    Error,
    /// The plugin sent `host/message` while it handled the event.
    HostMessage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub plugin: String,
    pub event: String,
    pub kind: OutcomeKind,
    pub text: String,
}

/// The answer to a `host/…` request a plugin sends while it handles an event.
pub(crate) fn host_during_event(plugin: &str, event: &str, method: &str, params: &Json) -> Result<Json, HostError> {
    match method {
        "host/log" => {
            let text: String = params.get("text").and_then(Json::as_str).unwrap_or("").chars().take(4000).collect();
            log::info!("plugin {plugin}: {text}");
            Ok(json!({}))
        }
        "host/message" => {
            let text: String = params.get("text").and_then(Json::as_str).unwrap_or("").chars().take(4000).collect();
            push_outcome(Outcome { plugin: plugin.to_string(), event: event.to_string(), kind: OutcomeKind::HostMessage, text });
            Ok(json!({"result": 1}))
        }
        // Protocol 2.2: forgetting kept results is no edit (the app recalculates in its own time).
        "host/functions/invalidate" => crate::invalidate_request(plugin, params),
        "host/sync" | "host/vbaProject/get" | "host/vbaProject/set" => {
            let message = format!("{method} isn't available during {event}: events are notifications, not edits");
            Err(HostError { code: -32000, message: message.clone(), data: json!({"code": "AccessDenied", "message": message, "action": Json::Null}) })
        }
        _ => Err(HostError::unknown()),
    }
}

/// How long the app waits for each plugin's answer to a `documentOpened` that comes before the
/// opening recalculation (protocol 2.2): the recalculation goes ahead after it.
pub const OPENED_BEFORE_CALC_TIMEOUT: Duration = Duration::from_secs(10);

/// Sends `event` to one plugin and records what came of it. `deadline` is the shared budget:
/// queue waiting, connection acquisition and the request all count against it.
fn deliver(plugin: &crate::Plugin, event: &str, params: &Json, wait: Duration, deadline: std::time::Instant) {
    let id = plugin.manifest.id.clone();
    let method = format!("events/{event}");
    let r = plugin.request_until(&method, params.clone(), wait, deadline, &mut |m, p| host_during_event(&id, event, m, p));
    match r {
        Ok(answer) => {
            if let Some(text) = answer.get("message").and_then(Json::as_str).map(str::trim).filter(|t| !t.is_empty()) {
                push_outcome(Outcome { plugin: id, event: event.to_string(), kind: OutcomeKind::Message, text: text.chars().take(4000).collect() });
            }
        }
        Err(e) => {
            log::warn!("plugin {id}: {method}: {e}");
            push_outcome(Outcome { plugin: id, event: event.to_string(), kind: OutcomeKind::Error, text: e.chars().take(4000).collect() });
        }
    }
}

/// The loaded, active (on, not blocked) plugins that declared `event`.
pub fn subscribers(event: &str) -> Vec<std::sync::Arc<crate::Plugin>> {
    crate::list().into_iter().filter(|p| p.active() && p.manifest.office.is_none() && p.manifest.events.iter().any(|e| e == event)).collect()
}

fn outcomes() -> &'static std::sync::Mutex<std::collections::VecDeque<Outcome>> {
    static OUTCOMES: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<Outcome>>> = std::sync::OnceLock::new();
    OUTCOMES.get_or_init(Default::default)
}

fn push_outcome(o: Outcome) {
    let mut q = crate::lock(outcomes());
    if q.len() >= MAX_OUTCOMES {
        q.pop_front();
    }
    q.push_back(o);
}

/// What the plugins answered to the events since the last call, oldest first.
pub fn take_outcomes() -> Vec<Outcome> {
    crate::lock(outcomes()).drain(..).collect()
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{deliver_now, dispatch, pending, wait_idle};

#[cfg(target_arch = "wasm32")]
pub use web::{deliver_now, dispatch, pending, wait_idle};

#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;

    /// The web app has no plugins: nothing to send.
    pub fn dispatch(_event: &str, _params: Json) {}
    pub fn deliver_now(_event: &str, _params: Json, _wait: Duration) {}
    pub fn pending() -> usize {
        0
    }
    pub fn wait_idle(_timeout: Duration) -> bool {
        true
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // off wasm only: the clock works here
mod native {
    use std::collections::VecDeque;
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::Instant;

    use super::{Duration, Json, deliver, subscribers, timeout};

    struct Queue {
        /// Event, params, and the plugin instances that were subscribed when it was queued.
        jobs: VecDeque<(String, Json, Vec<Arc<crate::Plugin>>)>,
        /// Events queued or being delivered.
        pending: usize,
        worker: bool,
    }

    fn queue() -> &'static (Mutex<Queue>, Condvar) {
        static QUEUE: OnceLock<(Mutex<Queue>, Condvar)> = OnceLock::new();
        QUEUE.get_or_init(|| (Mutex::new(Queue { jobs: VecDeque::new(), pending: 0, worker: false }), Condvar::new()))
    }

    /// Sends `event` with `params` to every plugin that declared it, on the events thread: this
    /// returns at once. Nothing happens when no plugin wants it.
    pub fn dispatch(event: &str, params: Json) {
        let subs = subscribers(event);
        if subs.is_empty() {
            return;
        }
        enqueue(event, params, subs);
    }

    /// Most queued document events: a plugin that keeps up with its events never approaches it;
    /// an unbounded stream drops the oldest queued event and says so.
    const MAX_JOBS: usize = 10_000;

    fn push_job(q: &mut Queue, event: &str, params: Json, recipients: Vec<Arc<crate::Plugin>>) {
        if q.jobs.len() >= MAX_JOBS {
            q.jobs.pop_front();
            q.pending = q.pending.saturating_sub(1);
            log::warn!("plugin events: more than {MAX_JOBS} queued; the oldest was dropped");
        }
        q.jobs.push_back((event.to_string(), params, recipients));
        q.pending += 1;
    }

    fn enqueue(event: &str, params: Json, recipients: Vec<Arc<crate::Plugin>>) {
        let (lock, cv) = queue();
        let mut q = crate::lock(lock);
        if !q.worker {
            let spawned = std::thread::Builder::new().name("plugin-events".into()).spawn(work);
            if let Err(e) = spawned {
                log::warn!("plugin events: can't start the events thread: {e}");
                return;
            }
            q.worker = true;
        }
        push_job(&mut q, event, params, recipients);
        cv.notify_all();
    }

    fn work() {
        let (lock, cv) = queue();
        loop {
            let job = {
                let mut q = crate::lock(lock);
                loop {
                    if let Some(job) = q.jobs.pop_front() {
                        break job;
                    }
                    q = match cv.wait(q) {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                }
            };
            let (event, params, recipients) = job;
            for plugin in recipients {
                if !plugin.enabled() || crate::get(&plugin.manifest.id).is_none_or(|p| !Arc::ptr_eq(&p, &plugin)) {
                    continue;
                }
                // A plugin's misbehaviour must not end the thread (the next events still go out).
                let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let wait = timeout(&event);
                    deliver(&plugin, &event, &params, wait, Instant::now() + wait)
                }));
                if ok.is_err() {
                    log::warn!("plugin {}: events/{event} failed unexpectedly", plugin.manifest.id);
                }
            }
            let mut q = crate::lock(lock);
            q.pending = q.pending.saturating_sub(1);
            cv.notify_all();
        }
    }

    /// Sends `event` to every plugin that declared it and waits for their answers, each at most
    /// `wait` (protocol 2.2: `documentOpened` before the opening recalculation). Events queued
    /// before it are delivered first (waiting at most `wait` for them), so the order holds. A
    /// plugin busy on this thread (one whose command opened the file) gets it on the events
    /// thread instead, after the fact.
    pub fn deliver_now(event: &str, params: Json, wait: Duration) {
        let subs = subscribers(event);
        if subs.is_empty() {
            return;
        }
        // One deadline for the queued events and every plugin's delivery: a plugin busy with a
        // slow event cannot push the opening wait past its documented bound.
        let deadline = Instant::now() + wait;
        if !wait_idle_until(deadline) {
            // Earlier notifications used the whole opening wait. Do not skip the opening event:
            // every subscribed plugin must still be offered it (and, once the deadline has passed,
            // counted as a timeout) before `file.open` settles and formulas call the plugin.
            log::warn!("plugin events: earlier events used the {wait:?} opening wait; delivering {event} anyway");
        }
        let mut later = false;
        for plugin in subs {
            if crate::BUSY.with(|b| b.borrow().contains(&plugin.manifest.id)) {
                later = true;
                continue;
            }
            if Instant::now() >= deadline {
                // The attempt below still counts this recipient's timeout, but nothing was sent;
                // queue it so a slow unrelated plugin cannot make this subscriber miss the event.
                enqueue(event, params.clone(), vec![plugin.clone()]);
            }
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| deliver(&plugin, event, &params, wait, deadline)));
            if ok.is_err() {
                log::warn!("plugin {}: events/{event} failed unexpectedly", plugin.manifest.id);
            }
        }
        if later {
            dispatch_busy(event, params);
        }
    }

    /// The events thread's delivery of `event` to the plugins busy on the caller's thread (the
    /// others already had it).
    fn dispatch_busy(event: &str, params: Json) {
        let busy: Vec<String> = crate::BUSY.with(|b| b.borrow().clone());
        let recipients: Vec<_> = subscribers(event).into_iter().filter(|p| busy.contains(&p.manifest.id)).collect();
        enqueue(event, params, recipients);
    }

    /// Events queued or being delivered.
    pub fn pending() -> usize {
        crate::lock(&queue().0).pending
    }

    /// Waits until every event sent so far has been delivered, at most `timeout`. True when they
    /// all were.
    pub fn wait_idle(timeout: Duration) -> bool {
        wait_idle_until(Instant::now() + timeout)
    }

    fn wait_idle_until(deadline: Instant) -> bool {
        let (lock, cv) = queue();
        let mut q = crate::lock(lock);
        while q.pending > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            q = match cv.wait_timeout(q, left) {
                Ok((g, _)) => g,
                Err(p) => p.into_inner().0,
            };
        }
        true
    }

    #[cfg(test)]
    mod enqueue_tests {
        use super::*;

        #[test]
        fn the_event_queue_is_bounded() {
            let mut q = Queue { jobs: std::collections::VecDeque::new(), pending: 0, worker: false };
            for _ in 0..=MAX_JOBS {
                push_job(&mut q, "documentSaved", Json::Null, Vec::new());
            }
            assert_eq!(q.jobs.len(), MAX_JOBS, "the oldest event is dropped past the cap");
            assert_eq!(q.pending, MAX_JOBS, "a dropped job is not left pending");
        }
    }
}
