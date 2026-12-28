//! Protocol 2: the push channel. Every running plugin's standard output is read all the time;
//! what a plugin sends on its own (notifications, and requests to the *anytime* methods) lands
//! here, for the app to take in its main loop ([`take`]) and answer ([`crate::Plugin::respond`]).
//! Answers to the app's own requests still go to the request that waits for them.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};

use serde_json::Value as Json;

/// Longest line (64 MiB, protocol 2.0.1: a 16 MiB update in base64 must fit); a longer
/// notification is dropped and counts as one failure.
pub const MAX_PUSH_LINE: usize = 64 << 20;
/// More messages than this per second, for [`FLOOD_SECONDS`] seconds in a row, and the plugin
/// is stopped and marked failed.
pub const FLOOD_RATE: u32 = 1_000;
pub const FLOOD_SECONDS: u32 = 5;
/// Messages kept for the app; older ones go first when a host never takes them.
const MAX_QUEUED: usize = 20_000;
/// Total payload kept, beyond [`MAX_QUEUED`]: 16 MiB collaboration updates arriving faster
/// than the app takes them must not add up to gigabytes.
const MAX_QUEUED_BYTES: usize = 256 << 20;

/// What a plugin pushed.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// A JSON-RPC notification (no `id`) or request (with the plugin's own `id`).
    Message(Json),
    /// The process exited (or its output broke): `why`, and the connection generation the
    /// event came from, so a replacement's exit isn't mistaken for this one's.
    Exited { why: String, generation: u64 },
    /// A message longer than [`MAX_PUSH_LINE`] was dropped.
    Overlong,
    /// The plugin flooded the app and was cut off.
    Flood,
    /// A collaboration update was evicted because the app was not taking pushes; ask the room
    /// to synchronize again rather than leaving a replica silently stale.
    Overflow,
}

/// One pushed message, the plugin it came from and the connection generation that sent it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pushed {
    pub plugin: String,
    pub incoming: Incoming,
    pub generation: u64,
}

/// One queued message, with the payload bytes it holds.
struct Queued {
    pushed: Pushed,
    bytes: usize,
}

/// The queue, with a running byte total so pushes and drains don't re-sum every time.
#[derive(Default)]
struct Queue {
    items: std::collections::VecDeque<Queued>,
    bytes: usize,
}

fn bytes_of(incoming: &Incoming) -> usize {
    match incoming {
        Incoming::Message(m) => m.to_string().len() + 24,
        Incoming::Exited { why, .. } => why.len() + 48,
        Incoming::Overlong | Incoming::Flood | Incoming::Overflow => 48,
    }
}

fn queue() -> &'static Mutex<Queue> {
    static Q: LazyLock<Mutex<Queue>> = LazyLock::new(Default::default);
    &Q
}

/// Records a flood: the plugin is failed at once, so an automatic restart cannot advance the
/// connection generation and make the app discard this queued notice as stale.
pub(crate) fn flood(plugin: &str, generation: u64) {
    if let Some(p) = crate::get(plugin) {
        p.fail_if_generation(generation, "stopped: it sent more than 1,000 messages a second");
    }
    push(plugin, Incoming::Flood, generation);
}

pub(crate) fn push(plugin: &str, incoming: Incoming, generation: u64) {
    let mut q = crate::lock(queue());
    // Lifecycle events are coalesced per connection: a queued Flood/Exited can never be
    // evicted by unrelated payloads, and a replacement's event supersedes its predecessor's.
    // An older generation's delayed event must not remove a newer generation's event.
    let lifecycle = matches!(incoming, Incoming::Flood | Incoming::Overflow | Incoming::Exited { .. });
    if lifecycle {
        // A delayed event from an older generation than a queued lifecycle event is obsolete:
        // it must neither replace nor ride along with the newer event.
        let newer_queued = q.items.iter().any(|m| {
            m.pushed.plugin == plugin && m.pushed.generation > generation && matches!(m.pushed.incoming, Incoming::Flood | Incoming::Exited { .. })
        });
        if newer_queued {
            return;
        }
        // A flooding connection's Flood notice must not be replaced by that same connection's
        // exit: the plugin has to stay failed until it is reloaded.
        if matches!(incoming, Incoming::Exited { .. })
            && q.items.iter().any(|m| m.pushed.plugin == plugin && m.pushed.generation == generation && m.pushed.incoming == Incoming::Flood)
        {
            return;
        }
        q.items.retain(|m| {
            !(m.pushed.plugin == plugin
                && m.pushed.generation <= generation
                && matches!(m.pushed.incoming, Incoming::Flood | Incoming::Exited { .. }))
        });
        q.bytes = q.items.iter().map(|m| m.bytes).sum();
    }
    let bytes = bytes_of(&incoming);
    let mut overflowed: Vec<(String, u64)> = Vec::new();
    // Full either by count or by bytes: the oldest *payload* goes first. Lifecycle records stay.
    while q.items.len() >= MAX_QUEUED || q.bytes + bytes > MAX_QUEUED_BYTES {
        let Some(i) = q
            .items
            .iter()
            .position(|m| matches!(&m.pushed.incoming, Incoming::Message(msg) if msg.get("method").and_then(Json::as_str) != Some("collab/leave")))
        else {
            // A lifecycle transition (the process exited) is never dropped: it is what marks
            // the transport's rooms offline. Payloads are rejected so the queue stays bounded.
            if !matches!(incoming, Incoming::Message(_)) {
                q.items.push_back(Queued { pushed: Pushed { plugin: plugin.to_string(), incoming, generation }, bytes });
                q.bytes = q.bytes.saturating_add(bytes);
            } else if matches!(&incoming, Incoming::Message(msg) if msg.get("method").and_then(Json::as_str) == Some("collab/leave")) {
                // A terminal room notification is admitted even when the queue is full of other
                // close records, but keep a bounded per-plugin history so a flooding plugin
                // cannot grow the queue without limit.
                let leaves: Vec<usize> = q
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        matches!(&m.pushed.incoming, Incoming::Message(msg) if msg.get("method").and_then(Json::as_str) == Some("collab/leave"))
                            && m.pushed.plugin == plugin
                    })
                    .map(|(i, _)| i)
                    .collect();
                if leaves.len() >= 64
                    && let Some(old) = q.items.remove(leaves[0])
                {
                    q.bytes = q.bytes.saturating_sub(old.bytes);
                }
                if q.bytes.saturating_add(bytes) > MAX_QUEUED_BYTES {
                    for (plugin, generation) in overflowed {
                        q.items.retain(|m| {
                            !(matches!(m.pushed.incoming, Incoming::Overflow) && m.pushed.plugin == plugin && m.pushed.generation == generation)
                        });
                        q.items.push_back(Queued { pushed: Pushed { plugin, incoming: Incoming::Overflow, generation }, bytes: 0 });
                    }
                    log::warn!("plugin {plugin}: the push queue's byte budget is full; the close notification was dropped");
                    return;
                }
                q.items.push_back(Queued { pushed: Pushed { plugin: plugin.to_string(), incoming, generation }, bytes });
                q.bytes = q.bytes.saturating_add(bytes);
            } else {
                if let Incoming::Message(msg) = &incoming
                    && msg.get("method").and_then(Json::as_str).is_some_and(|m| m == "collab/update" || m == "collab/sync1" || m == "collab/sync2")
                {
                    overflowed.push((plugin.to_string(), generation));
                }
                log::warn!("plugin {plugin}: the push queue holds only close notifications; the new message was dropped");
            }
            // Report updates already evicted before this admission decision.
            for (plugin, generation) in overflowed {
                q.items
                    .retain(|m| !(matches!(m.pushed.incoming, Incoming::Overflow) && m.pushed.plugin == plugin && m.pushed.generation == generation));
                q.items.push_back(Queued { pushed: Pushed { plugin, incoming: Incoming::Overflow, generation }, bytes: 0 });
            }
            return;
        };
        let Some(old) = q.items.remove(i) else { break };
        q.bytes = q.bytes.saturating_sub(old.bytes);
        if matches!(&old.pushed.incoming, Incoming::Message(m) if m.get("method").and_then(Json::as_str).is_some_and(|m| m == "collab/update" || m == "collab/sync1" || m == "collab/sync2"))
            && !overflowed.iter().any(|(p, g)| p == &old.pushed.plugin && *g == old.pushed.generation)
        {
            overflowed.push((old.pushed.plugin.clone(), old.pushed.generation));
        }
        log::warn!("plugin {}: the app isn't taking pushed messages; the oldest was dropped", old.pushed.plugin);
    }
    q.items.push_back(Queued { pushed: Pushed { plugin: plugin.to_string(), incoming, generation }, bytes });
    q.bytes = q.bytes.saturating_add(bytes);
    for (plugin, generation) in overflowed {
        // One recovery notice per affected connection, replacing an older one.
        q.items.retain(|m| !(matches!(m.pushed.incoming, Incoming::Overflow) && m.pushed.plugin == plugin && m.pushed.generation == generation));
        q.items.push_back(Queued { pushed: Pushed { plugin, incoming: Incoming::Overflow, generation }, bytes: 0 });
    }
}

/// Everything pushed since the last call, oldest first.
pub fn take() -> Vec<Pushed> {
    let mut q = crate::lock(queue());
    let out = q.items.drain(..).map(|m| m.pushed).collect();
    q.bytes = 0;
    out
}

/// Takes only `plugin`'s messages (tests, and hosts that serve one plugin at a time).
pub fn take_for(plugin: &str) -> Vec<Pushed> {
    let mut q = crate::lock(queue());
    let mut mine = VecDeque::new();
    let mut rest = VecDeque::new();
    for m in q.items.drain(..) {
        if m.pushed.plugin == plugin {
            mine.push_back(m);
        } else {
            rest.push_back(m);
        }
    }
    // recompute total for remaining
    let mut total = 0usize;
    for m in &rest {
        total = total.saturating_add(m.bytes);
    }
    q.items = rest;
    q.bytes = total;
    mine.into_iter().map(|m| m.pushed).collect()
}

/// Whether anything is waiting.
pub fn pending() -> bool {
    !crate::lock(queue()).items.is_empty()
}

/// Counts messages per second and says when a plugin floods.
#[derive(Debug, Default)]
pub(crate) struct FloodMeter {
    second: u64,
    count: u32,
    over: u32,
}

impl FloodMeter {
    /// Records a message at `now_secs`; true once the plugin has flooded for long enough.
    pub(crate) fn hit(&mut self, now_secs: u64) -> bool {
        if now_secs != self.second {
            if now_secs == self.second + 1 && self.count > FLOOD_RATE {
                self.over += 1;
            } else {
                self.over = 0;
            }
            self.second = now_secs;
            self.count = 0;
        }
        self.count += 1;
        // The current second counts once it is over the rate.
        self.over + u32::from(self.count > FLOOD_RATE) >= FLOOD_SECONDS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The queue is process-wide: the queue tests take turns so one's `take()` can't drain the
    /// other's fixture.
    static QUEUE_TESTS: Mutex<()> = Mutex::new(());

    fn queue_test_lock() -> std::sync::MutexGuard<'static, ()> {
        QUEUE_TESTS.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn the_queue_stays_under_its_byte_budget() {
        let _one = queue_test_lock();
        // 300 × 1 MiB updates arrive faster than the app takes them: count alone allows 20,000
        // of them (6 GiB); the bytes budget drops the oldest instead.
        let one_mib = Json::String("x".repeat(1 << 20));
        for _ in 0..300 {
            push("t.push.bytes", Incoming::Message(one_mib.clone()), 1);
        }
        let kept = take();
        assert!(kept.len() < 300, "{} kept", kept.len());
        let total: usize = kept.iter().map(|p| bytes_of(&p.incoming)).sum();
        assert!(total <= MAX_QUEUED_BYTES, "{total} bytes kept");
    }

    #[test]
    fn flooding_is_measured_over_five_seconds() {
        let mut m = FloodMeter::default();
        for s in 0..4 {
            for _ in 0..=FLOOD_RATE {
                assert!(!m.hit(s));
            }
        }
        for _ in 0..FLOOD_RATE {
            assert!(!m.hit(4));
        }
        assert!(m.hit(4));
        // A quiet second resets it.
        let mut m = FloodMeter::default();
        for s in [0, 1, 2, 3, 5, 6] {
            for _ in 0..=FLOOD_RATE {
                assert!(!m.hit(s));
            }
        }
    }

    #[test]
    fn lifecycle_events_survive_payload_eviction() {
        let _one = queue_test_lock();
        let _ = super::take();
        push("t.lifecycle", Incoming::Flood, 1);
        for i in 0..MAX_QUEUED {
            push("t.lifecycle", Incoming::Message(json!({"n": i})), 1);
        }
        let all = super::take();
        assert!(all.iter().any(|p| p.incoming == Incoming::Flood && p.generation == 1), "the flood notice must not be evicted");
        assert!(all.iter().any(|p| matches!(p.incoming, Incoming::Message(_))));
        push("t.lifecycle", Incoming::Flood, 2);
        let all = super::take();
        assert_eq!(all.iter().filter(|p| p.incoming == Incoming::Flood).count(), 1, "a replacement's notice supersedes the old one");
        assert_eq!(all[0].generation, 2);
    }

    #[test]
    fn an_older_lifecycle_event_does_not_remove_a_newer_one() {
        let _one = queue_test_lock();
        let _ = super::take();
        push("t.generations", Incoming::Exited { why: "new".into(), generation: 2 }, 2);
        push("t.generations", Incoming::Exited { why: "old".into(), generation: 1 }, 1);
        let all = super::take();
        assert_eq!(all.len(), 1, "the obsolete older event must be discarded: {all:?}");
        assert!(
            all[0].generation == 2 && matches!(&all[0].incoming, Incoming::Exited { why, .. } if why == "new"),
            "the newer generation's exit must stay queued: {all:?}"
        );
    }

    #[test]
    fn a_flood_marks_the_plugin_failed_before_the_queue_is_drained() {
        let _one = queue_test_lock();
        let _ = super::take();
        let m = crate::Manifest::parse(r#"{"id": "t.push.flood", "name": "Flood", "version": "1.0.0", "run": {"command": "true"}}"#).unwrap();
        crate::install(m, std::env::temp_dir()).unwrap();
        let p = crate::get("t.push.flood").unwrap();
        flood("t.push.flood", 1);
        assert!(!p.failed(), "a flood from an old connection must not fail the current instance");
        let all = super::take();
        assert!(all.iter().any(|m| m.incoming == Incoming::Flood && m.generation == 1));
        flood("t.push.flood", 0);
        assert!(p.failed(), "the current connection's flood fails the plugin before the app drains the queue");
        assert!(p.ensure_running().is_err(), "a failed plugin cannot be restarted into a new generation");
        assert!(crate::unload("t.push.flood"));
    }

    #[test]
    fn a_flood_notice_is_not_replaced_by_the_same_connections_exit() {
        let _one = queue_test_lock();
        let _ = super::take();
        push("t.flood", Incoming::Flood, 3);
        push("t.flood", Incoming::Exited { why: "exited after the flood".into(), generation: 3 }, 3);
        let all = super::take();
        assert_eq!(all.len(), 1, "only the stronger lifecycle event stays queued: {all:?}");
        assert_eq!(all[0].incoming, Incoming::Flood);
        assert_eq!(all[0].generation, 3);
    }
}
