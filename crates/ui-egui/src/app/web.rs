//! Fetching for Data › From Web: the engine's jobs ([`gridcraft_engine::web`]) run on worker threads
//! with the host's fetcher, so a slow site never holds up the window, and refreshes by time run
//! while a workbook is open, also when nobody touches the app.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use gridcraft_engine::web::{Delivered, WebJob, WebResponse};

use super::commands::about_web_connections as is_ours;
use super::{Json, Notice, NoticeKind, SheetApp, dialogs, json};

/// Fetches one address, on a worker thread; the error is part of a sentence for the person.
pub type FetchWeb = std::sync::Arc<dyn Fn(&str) -> Result<WebResponse, String> + Send + Sync>;

/// The dialog name the action of the notice that offers to allow sites carries. `open_dialog`
/// allows the one site the notice names, or opens Queries & Connections when it names several.
const ALLOW: &str = "allowConnections";

/// Responses being fetched or held until they can be written; the other addresses wait.
const AT_ONCE: usize = 4;

/// The fetches under way.
#[derive(Default)]
pub struct WebFetches {
    queued: VecDeque<WebJob>,
    running: Vec<(u64, Receiver<Result<WebResponse, String>>)>,
    /// Arrived, and not written yet.
    arrived: Vec<(u64, Result<WebResponse, String>)>,
    /// By window: what its notice offers to allow.
    offered: HashMap<u64, Offer>,
    /// Workbooks whose offer the person dismissed: they are not asked again.
    declined: HashSet<u64>,
    /// Failures in workbooks that weren't shown, by workbook and table: said once they are.
    unsaid: HashMap<(u64, Option<u32>), String>,
}

/// What a window's notice offers to allow.
struct Offer {
    /// The workbook (document uid) whose sites they are.
    doc: u64,
    /// The sites the notice names.
    sites: Vec<String>,
    /// Whether the notice with these sites was in front of the person before a press began.
    /// Allow counts only then: sites that join under a click were not shown to them.
    drawn: bool,
}

/// Whether `notice` is the offer to allow sites.
fn is_offer(notice: &Notice) -> bool {
    notice.action.as_ref().is_some_and(|(_, action)| action == ALLOW)
}

impl SheetApp {
    /// Starts due and asked-for fetches and writes what has arrived. Part of `logic`, so it runs
    /// in a window that is idle, hidden or minimized too: the next refresh by time wakes it.
    pub(super) fn poll_web(&mut self, ctx: &egui::Context) {
        self.session.web.host = self.services.fetch_web.is_some();
        let Some(fetch) = self.services.fetch_web.clone() else { return };
        // What is kept about a workbook goes when it closes.
        let session = &self.session;
        self.web.declined.retain(|uid| session.document_index(*uid).is_some());
        self.web.unsaid.retain(|(uid, _), _| session.document_index(*uid).is_some());
        // A notice belongs to its window: the active one's is in place before any is shown.
        self.follow_active_window();
        self.offer_web_sites(ctx);
        if self.notice.is_none()
            && let Some(uid) = self.session.active().map(|d| d.uid)
            && let Some(key) = self.web.unsaid.keys().find(|(doc, _)| *doc == uid).copied()
            && let Some(text) = self.web.unsaid.remove(&key)
        {
            self.web_notice(text);
        }
        if let Some(next) = self.session.tick_web(crate::monotonic_ms()) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((next / 1000.0).clamp(0.0, 3600.0)));
        }
        self.web.queued.extend(self.session.take_web_jobs());
        let session = &self.session;
        self.web.queued.retain(|job| session.wants_web_job(job.id));
        self.web.arrived.retain(|(id, _)| session.wants_web_job(*id));
        while self.web.running.len() < AT_ONCE {
            // A look-up is not written, so it doesn't wait behind data held until an edit ends.
            let next = if self.web.running.len() + self.web.arrived.len() < AT_ONCE {
                self.web.queued.pop_front()
            } else {
                let look = self.web.queued.iter().position(|job| self.session.is_web_look(job.id));
                look.and_then(|i| self.web.queued.remove(i))
            };
            let Some(job) = next else { break };
            let (send, receive) = channel();
            let (fetch, ctx) = (fetch.clone(), ctx.clone());
            let started = std::thread::Builder::new().name("web-fetch".into()).spawn(move || {
                let _ = send.send(fetch(&job.url));
                ctx.request_repaint();
            });
            match started {
                Ok(_) => self.web.running.push((job.id, receive)),
                Err(_) => self.web.arrived.push((job.id, Err("the download couldn't start".into()))),
            }
        }
        let arrived = &mut self.web.arrived;
        self.web.running.retain(|(id, receive)| match receive.try_recv() {
            Err(TryRecvError::Empty) => true,
            Ok(r) => {
                arrived.push((*id, r));
                false
            }
            Err(TryRecvError::Disconnected) => {
                arrived.push((*id, Err("the download stopped".into())));
                false
            }
        });
        if !self.web.queued.is_empty() && self.web.running.len() + self.web.arrived.len() < AT_ONCE {
            ctx.request_repaint();
        }
        // Cells don't change under an edit in progress, in this window or another: data waits
        // until it is entered or left. What a look-up found is only shown, so it is handed over.
        let editing = self.editor.is_some() || self.text_box_editor.is_some() || self.parked_window_with_draft().is_some();
        let session = &self.session;
        let (ready, held): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.web.arrived).into_iter().partition(|(id, _)| !editing || session.is_web_look(*id));
        self.web.arrived = held;
        if ready.is_empty() {
            return;
        }
        for (id, response) in ready {
            if let Some(delivered) = self.session.deliver_web(id, response) {
                #[cfg(not(target_arch = "wasm32"))]
                if let (Some(roots), Ok(written)) = (&delivered.agent, &delivered.result)
                    && written["changed"] != json!(false)
                {
                    // What an agent's fetch wrote is its change: AutoSave stays in its folders.
                    self.agent_changed.insert(delivered.doc, roots.clone());
                }
                self.tell_web(delivered);
            }
        }
        self.after_engine();
        ctx.request_repaint();
    }

    /// Offers to allow the sites of a workbook whose connections refresh without being asked (when
    /// it opens, or by time) and may not fetch yet: a notice that names the sites. Its action is
    /// Allow for one site, and Queries & Connections for several: there each site has a row and
    /// an Allow of its own. Offering allows nothing, and a workbook whose connections refresh by
    /// hand only is not asked: Queries & Connections allows its sites when one is to be refreshed.
    fn offer_web_sites(&mut self, ctx: &egui::Context) {
        let shown = self.notice.as_ref().is_some_and(is_offer);
        let active = self.session.active().map(|d| (d.uid, d.wb.web_connections.iter().any(|c| c.refresh_on_open || c.interval_minutes > 0)));
        let session = &self.session;
        self.web.offered.retain(|window, _| session.window(*window).is_some());
        let (Some(window), Some((uid, by_itself))) = (self.ui_window(), active) else { return };
        // Dismissed: not asked again, in any window of the workbook. Replaced by another notice:
        // asked again when there is room.
        if !shown && self.web.offered.remove(&window).is_some() && self.notice.is_none() {
            self.web.declined.insert(uid);
            self.withdraw_web_offers(uid);
        }
        if !shown && (!by_itself || self.notice.is_some() || self.web.declined.contains(&uid)) {
            return;
        }
        let web = self.session.run("data.webConnections", json!({})).unwrap_or(Json::Null);
        // Allow lets the workbook fetch from the sites the notice names: the ones that a connection
        // wants to refresh from by itself now. A connection refreshed by hand didn't ask.
        let offer = dialogs::sites_asked_for(&web);
        if offer.is_empty() || (shown && self.web.declined.contains(&uid)) {
            // Allowed since, or dismissed in another window of the workbook: nothing is left to offer.
            if shown {
                self.notice = None;
                self.web.offered.remove(&window);
            }
            return;
        }
        if shown && let Some(same) = self.web.offered.get_mut(&window).filter(|o| o.sites == offer) {
            // The frame before this one drew it; a click under way began on what was there before.
            same.drawn |= dialogs::web::pointer_at_rest(ctx);
            return;
        }
        let names = dialogs::site_names(&offer);
        let sites = [("sites", names.as_str())];
        let lang = self.ui.language;
        let (text, label) = if offer.len() == 1 {
            let text = lang.tr_fill("Web connections in this workbook want to refresh from {sites}. Nothing is fetched until you allow it.", &sites);
            (text, lang.tr("Allow"))
        } else {
            let text = lang.tr_fill(
                "Web connections in this workbook want to refresh from {sites}. Nothing is fetched from a site until you allow it in Queries & Connections.",
                &sites,
            );
            (text, lang.tr("Queries & Connections…"))
        };
        craft_ui::runtime::access::announce(ctx, text.clone(), craft_ui::runtime::access::Politeness::Polite);
        self.notice = Some(Notice { text, kind: NoticeKind::Warning, action: Some((label.to_string(), ALLOW.to_string())) });
        self.web.offered.insert(window, Offer { doc: uid, sites: offer, drawn: false });
    }

    /// What the notice offers while it is about the workbook that is shown: the sites it names,
    /// and whether the person has had them in front of them.
    pub(super) fn web_offer(&self) -> Option<(Vec<String>, bool)> {
        let uid = self.session.active()?.uid;
        self.web.offered.get(&self.ui_window()?).filter(|o| o.doc == uid).map(|o| (o.sites.clone(), o.drawn))
    }

    /// The one site the notice's Allow is for, as it is shown: the button is named after it.
    pub(super) fn web_offer_site(&self) -> Option<String> {
        let (sites, _) = self.web_offer().filter(|_| self.notice.as_ref().is_some_and(is_offer))?;
        match sites.as_slice() {
            [site] => Some(dialogs::site_name(site).to_owned()),
            _ => None,
        }
    }

    /// The person allowed the sites of the workbook that is shown, with the notice's Allow or the
    /// pane's: the offer was answered, not dismissed, so a site that waits later is offered again.
    /// The offer goes from every window of the workbook.
    pub(super) fn web_sites_allowed(&mut self) {
        if let Some(window) = self.ui_window() {
            self.web.offered.remove(&window);
        }
        if self.notice.as_ref().is_some_and(is_offer) {
            self.notice = None;
        }
        if let Some(uid) = self.session.active().map(|d| d.uid) {
            self.withdraw_web_offers(uid);
        }
    }

    /// Takes the offer to allow the sites of workbook `uid` from its other windows: it was answered
    /// in the one that is shown. A window still owed an offer gets it when it is shown next.
    fn withdraw_web_offers(&mut self, uid: u64) {
        let here = self.ui_window();
        let others: Vec<u64> = self.web.offered.iter().filter(|(window, o)| Some(**window) != here && o.doc == uid).map(|(w, _)| *w).collect();
        for window in others {
            self.web.offered.remove(&window);
            if let Some(notice) = self.parked_notice_mut(window)
                && notice.as_ref().is_some_and(is_offer)
            {
                *notice = None;
            }
        }
    }

    /// Says how a fetch ended, unless it is a preview (its dialog shows it), a refresh by time that
    /// worked, or one that keeps failing the same way. A refresh whose data came in while a
    /// PivotTable that reads it couldn't be refreshed says both. What went wrong is said where its
    /// workbook is shown: in the window in front, else in another window of the workbook that has
    /// room for a notice, else once the workbook is in front.
    fn tell_web(&mut self, d: Delivered) {
        let active = self.session.active().is_some_and(|a| a.uid == d.doc);
        let key = (d.doc, d.table);
        // An import that worked says nothing about another that failed.
        if d.result.is_ok() && d.table.is_some() {
            self.web.unsaid.remove(&key);
        }
        let lang = self.ui.language;
        let updated = format!("{}: {}", d.name, lang.tr("Data updated"));
        // What went wrong: the fetch, or PivotTables that read the table and couldn't follow it.
        let text = match &d.result {
            _ if d.name.is_empty() => return,
            Ok(written) => {
                let left = pivots_left(lang, written);
                if left.is_empty() {
                    if active && !d.timed {
                        self.toast = Some((updated, crate::now_ms()));
                    }
                    return;
                }
                format!("{updated}. {left}")
            }
            Err(_) if d.repeated && d.timed => return,
            Err(e) => format!("{}: {}", d.name, lang.tr_error(e)),
        };
        if active {
            return self.web_notice(text);
        }
        let here = self.ui_window();
        let others: Vec<u64> =
            self.session.windows().iter().filter(|w| w.doc_uid == d.doc && !w.hidden && Some(w.id) != here).map(|w| w.id).collect();
        let notice = self.web_notice_of(text.clone());
        let told = others.into_iter().any(|window| match self.parked_notice_mut(window) {
            Some(slot) if slot.as_ref().is_none_or(is_ours) => {
                *slot = Some(notice.clone());
                true
            }
            _ => false,
        });
        if !told {
            self.web.unsaid.insert(key, text);
        }
    }
}

/// The PivotTables that a refresh's result says couldn't follow the new data, each with why.
fn pivots_left(lang: crate::i18n::Language, written: &Json) -> String {
    let left = written.get("errors").and_then(Json::as_array).into_iter().flatten();
    let said = left.filter_map(|e| {
        let (name, why) = (e.get("pivot")?.as_str()?, lang.tr_error(e.get("error")?.as_str()?));
        Some(lang.tr_fill("PivotTable {name} was not refreshed: {reason}.", &[("name", name), ("reason", why.trim_end_matches('.'))]))
    });
    said.collect::<Vec<_>>().join(" ")
}
