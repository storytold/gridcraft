//! Office add-ins' task panes on the desktop: each pane's page is a system web view (`wry`:
//! WKWebView on macOS, WebView2 on Windows) laid over the pane GridCraft draws.
//!
//! Before the add-in's own scripts run, the page gets GridCraft's Office.js (`crates/office-js`,
//! built by `cargo xtask office-js` into an `office-js` folder next to the app). The page's
//! `context.sync()` messages arrive through the web view's IPC channel and are answered from
//! the workbook by [`gridcraft_ui_egui::office_pane::pump`]. Web views can only be created with
//! the window's handle, which the app has in `ui()`: [`Host::flush`] does the creating, moving and
//! answering once a frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gridcraft_ui_egui::office_pane::{EvalReply, EvalRouter, OfficeHost};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{Rect, WebView, WebViewBuilder};

/// Hosts that serve Microsoft's `office.js`, which an add-in page must never run in GridCraft:
/// the Windows web view resolves them to nothing.
#[cfg(target_os = "windows")]
const BLOCKED_HOSTS: &[&str] = &["appsforoffice.microsoft.com", "officeapis.public.onecdn.static.microsoft"];

/// WebView2's arguments: wry's defaults (which giving any replaces), and no address for
/// [`BLOCKED_HOSTS`].
#[cfg(target_os = "windows")]
fn browser_args() -> String {
    let rules: Vec<String> = BLOCKED_HOSTS.iter().map(|h| format!("MAP {h} ~NOTFOUND")).collect();
    format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --host-resolver-rules=\"{}\"",
        rules.join(", ")
    )
}

/// The scripts that make a page an Office add-in host: the bootstrap, the generated
/// `wasm-bindgen` glue and the library itself.
struct Library {
    script: String,
}

impl Library {
    /// Reads the built library from `GRIDCRAFT_OFFICE_JS`, `office-js` beside the executable, or
    /// (macOS) the app bundle's `Resources/office-js`.
    fn find() -> Option<Library> {
        let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("GRIDCRAFT_OFFICE_JS").map(Into::into).into_iter().collect();
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            dirs.push(dir.join("office-js"));
            // `cargo xtask office-js` writes target/office-js, one level beside target/release.
            dirs.push(dir.join("../office-js"));
            dirs.push(dir.join("../Resources/office-js"));
        }
        let dir = match dirs
            .into_iter()
            .find(|d| d.join("office_js.js").is_file() && d.join("office_js_bg.wasm").is_file() && d.join("bootstrap.js").is_file())
        {
            Some(d) => d,
            None => {
                log::warn!(
                    "Office add-ins: no directory has all of office_js.js, office_js_bg.wasm and bootstrap.js (set GRIDCRAFT_OFFICE_JS to a complete build)"
                );
                return None;
            }
        };
        let glue = std::fs::read_to_string(dir.join("office_js.js")).ok()?;
        let wasm = std::fs::read(dir.join("office_js_bg.wasm")).ok()?;
        let bootstrap = std::fs::read_to_string(dir.join("bootstrap.js")).unwrap_or_default();
        let script =
            format!("{bootstrap}\n{glue}\n;globalThis.__craftOfficeStart && globalThis.__craftOfficeStart(wasm_bindgen, \"{}\");", base64(&wasm));
        Some(Library { script })
    }
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk.first().copied().unwrap_or(0), chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(A.get(((n >> shift) & 63) as usize).copied().unwrap_or(b'A')));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A page: the web view once created, and what it should show.
struct View {
    url: String,
    /// The origin the pane may stay on. A navigation elsewhere is sent to the browser, so another
    /// site never inherits the add-in's Office.js and its permissions.
    origin: Rc<RefCell<String>>,
    webview: Option<WebView>,
    rect: egui::Rect,
    /// The window's pixels per point, updated by [`OfficeHost::show`]; a view loaded hidden has
    /// no frame size of its own until it is shown, so it starts at 1.
    scale: f32,
    visible: bool,
    /// Calls into the page's library waiting for the next flush (answers, function calls, events).
    scripts: Vec<String>,
    closed: bool,
}

/// The origin of an `https://` URL (`https://host[:port]`), if it has one. Ports are parsed
/// numerically (`:00443` is the default port) and IPv6 literals are canonicalized, so every
/// supported spelling of the same origin compares equal.
fn https_origin(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains(char::is_whitespace) || authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let (inside, after) = after_open.split_once(']')?;
        let ip = inside.parse::<std::net::Ipv6Addr>().ok()?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p),
            None if after.is_empty() => None,
            _ => return None,
        };
        (format!("[{ip}]"), port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (authority.to_string(), None),
        }
    };
    if host.is_empty() || (!host.starts_with('[') && host.contains(':')) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let port = match port {
        None => None,
        Some(p) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let n: u16 = p.parse().ok()?;
            (n != 443).then_some(n)
        }
    };
    Some(match port {
        Some(p) => format!("https://{host}:{p}"),
        None => format!("https://{host}"),
    })
}

/// Whether the pane may navigate to `url` in place: its own origin (the manifest's page) or
/// `about:blank`. Links to anywhere else open in the browser instead.
fn allowed_navigation(origin: &str, url: &str) -> bool {
    url == "about:blank" || https_origin(url).is_some_and(|candidate| candidate == origin)
}

#[derive(Default)]
struct Inner {
    views: HashMap<String, View>,
    inbox: Arc<Mutex<Vec<(String, String, f64)>>>,
    /// The egui context of the window these views belong to, so an IPC message can request a
    /// repaint even while the window is hidden.
    wake: Option<egui::Context>,
    library: Option<Rc<Library>>,
    missing_library_logged: bool,
    /// `office.eval` calls waiting for their page's answer (it comes through the IPC channel).
    evals: EvalRouter,
}

/// The web view host: one handle goes into [`gridcraft_ui_egui::Services::office`], the other
/// stays with the app for [`Host::flush`].
#[derive(Clone, Default)]
pub struct Host(Rc<RefCell<Inner>>);

impl Host {
    pub fn new() -> Host {
        let host = Host::default();
        host.0.borrow_mut().library = Library::find().map(Rc::new);
        host
    }

    /// Creates, moves, shows and hides the web views, and delivers the waiting scripts.
    pub fn flush(&self, window: &impl HasWindowHandle, ctx: &egui::Context) {
        let mut inner = self.0.borrow_mut();
        inner.wake = Some(ctx.clone());
        let inbox = inner.inbox.clone();
        let library = inner.library.clone();
        if library.is_none() && !inner.missing_library_logged && !inner.views.is_empty() {
            log::warn!("Office add-ins: no office-js library next to the app (build it with `cargo xtask office-js`)");
            inner.missing_library_logged = true;
        }
        let closed: Vec<String> = inner.views.iter().filter(|(_, v)| v.closed).map(|(k, _)| k.clone()).collect();
        for k in &closed {
            inner.evals.fail(k, "the add-in's page was closed");
        }
        inner.views.retain(|_, v| !v.closed);
        let wake = inner.wake.clone();
        let mut failed = Vec::new();
        for (key, view) in inner.views.iter_mut() {
            let bounds = view_bounds(view.rect, view.scale);
            if view.webview.is_none() {
                let k = key.clone();
                let inbox = inbox.clone();
                let wake = wake.clone();
                let nav_k = k.clone();
                let nav_inbox = inbox.clone();
                let origin = view.origin.clone();
                let loaded = view.url.clone();
                // The web view's first page-load callback is its initial load of `loaded`.
                // Later document loads (including a return to `loaded`) are new documents.
                let initial = Rc::new(std::cell::Cell::new(true));
                let load_initial = initial.clone();
                let load_loaded = loaded.clone();
                let load_inbox = nav_inbox.clone();
                let load_k = nav_k.clone();
                let mut builder = WebViewBuilder::new()
                    .with_url(view.url.clone())
                    .with_bounds(bounds)
                    .with_visible(view.visible)
                    .with_on_page_load_handler(move |event, url| {
                        if matches!(event, wry::PageLoadEvent::Started) && new_document(&load_initial, &load_loaded, &url) {
                            let mut q = match load_inbox.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            if q.len() < 10_000 {
                                q.push((load_k.clone(), r#"{"event":"navigated"}"#.into(), gridcraft_ui_egui::monotonic_ms()));
                            }
                        }
                    })
                    // Links that open a new window go to the browser, never a second web view —
                    // and only https, like a cross-origin navigation, so a script can't hand the
                    // system a `file:` or custom-app URL.
                    .with_new_window_req_handler(|url, _features| {
                        if url.starts_with("https://") {
                            crate::open_with_system(&url);
                        }
                        wry::NewWindowResponse::Deny
                    })
                    // The pane stays on the add-in's own origin. A cross-origin navigation is
                    // opened in the browser, so another site never gets the injected Office.js
                    // (and with it the add-in's permissions).
                    .with_navigation_handler(move |url: String| {
                        let allowed = allowed_navigation(&origin.borrow(), &url);
                        if !allowed && url.starts_with("https://") {
                            crate::open_with_system(&url);
                        }
                        allowed
                    })
                    .with_ipc_handler(move |req: wry::http::Request<String>| {
                        let mut q = match inbox.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        if q.len() < 10_000 {
                            q.push((k.clone(), req.into_body(), gridcraft_ui_egui::monotonic_ms()));
                        }
                        if let Some(ctx) = &wake {
                            ctx.request_repaint();
                        }
                    });
                if let Some(lib) = &library {
                    builder = builder.with_initialization_script(lib.script.clone());
                }
                #[cfg(target_os = "windows")]
                {
                    use wry::WebViewBuilderExtWindows;
                    builder = builder.with_additional_browser_args(browser_args());
                }
                match builder.build_as_child(window) {
                    Ok(w) => view.webview = Some(w),
                    Err(e) => {
                        log::warn!("Office add-in pane {key}: {e}");
                        view.closed = true;
                        failed.push(key.clone());
                        continue;
                    }
                }
            }
            if let Some(w) = &view.webview {
                let _ = w.set_bounds(bounds);
                let _ = w.set_visible(view.visible);
                for script in view.scripts.drain(..) {
                    if let Err(e) = w.evaluate_script(&script) {
                        log::warn!("Office add-in pane {key}: {e}");
                    }
                }
            }
        }
        for k in failed {
            inner.evals.fail(&k, "the add-in's web view couldn't be created");
        }
    }
}

/// Whether an allowed navigation is a new document (not the web view's initial load).
fn new_document(initial: &std::cell::Cell<bool>, loaded: &str, url: &str) -> bool {
    let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    !(initial.replace(false) && same(url, loaded))
}

/// The web view's physical bounds for a pane rectangle at the window's effective scale.
fn view_bounds(rect: egui::Rect, scale: f32) -> Rect {
    Rect {
        position: PhysicalPosition::new((rect.min.x * scale).round() as i32, (rect.min.y * scale).round() as i32).into(),
        size: PhysicalSize::new((rect.width().max(1.0) * scale).round() as u32, (rect.height().max(1.0) * scale).round() as u32).into(),
    }
}

/// `f(<json as a JS string>)`: a JSON string literal is a JavaScript string literal.
fn call(function: &str, arg: &str) -> String {
    let quoted = serde_json::to_string(arg).unwrap_or_else(|_| "\"\"".into());
    format!("globalThis.{function} && globalThis.{function}({quoted});")
}

impl OfficeHost for Host {
    fn show(&mut self, key: &str, url: &str, rect: egui::Rect, pixels_per_point: f32) {
        let mut inner = self.0.borrow_mut();
        let view = inner.views.entry(key.to_string()).or_insert_with(|| View {
            url: url.to_string(),
            origin: Rc::new(RefCell::new(https_origin(url).unwrap_or_default())),
            webview: None,
            rect,
            scale: pixels_per_point,
            visible: true,
            scripts: Vec::new(),
            closed: false,
        });
        if view.url != url {
            *view.origin.borrow_mut() = https_origin(url).unwrap_or_default();
        }
        if view.url != url
            && let Some(w) = &view.webview
        {
            let _ = w.load_url(url);
        }
        view.url = url.to_string();
        view.rect = rect;
        view.scale = pixels_per_point;
        view.visible = true;
    }
    fn hide(&mut self, key: &str) {
        if let Some(v) = self.0.borrow_mut().views.get_mut(key) {
            v.visible = false;
        }
    }
    fn close(&mut self, key: &str) {
        if let Some(v) = self.0.borrow_mut().views.get_mut(key) {
            v.closed = true;
            v.visible = false;
        }
    }
    fn load_hidden(&mut self, key: &str, url: &str) {
        let mut inner = self.0.borrow_mut();
        let view = inner.views.entry(key.to_string()).or_insert_with(|| View {
            url: url.to_string(),
            origin: Rc::new(RefCell::new(https_origin(url).unwrap_or_default())),
            webview: None,
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0)),
            scale: 1.0,
            visible: false,
            scripts: Vec::new(),
            closed: false,
        });
        if view.url != url {
            *view.origin.borrow_mut() = https_origin(url).unwrap_or_default();
        }
        if view.url != url
            && let Some(w) = &view.webview
        {
            let _ = w.load_url(url);
        }
        view.url = url.to_string();
    }
    fn take_messages(&mut self) -> Vec<(String, String)> {
        let inbox = self.0.borrow().inbox.clone();
        let messages = {
            let mut q = match inbox.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            std::mem::take(&mut *q)
        };
        // `office.eval` answers go to their callers; the rest to the pane.
        self.0.borrow_mut().evals.route(messages)
    }
    fn discard_messages(&mut self, key: &str) {
        let inbox = self.0.borrow().inbox.clone();
        let mut q = match inbox.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        q.retain(|(k, _, _)| k != key);
        // A navigation also invalidates outgoing scripts queued for the old document.
        if let Some(view) = self.0.borrow_mut().views.get_mut(key) {
            view.scripts.clear();
        }
    }
    fn eval(&mut self, key: &str, script: &str, reply: EvalReply) -> Option<u64> {
        let mut inner = self.0.borrow_mut();
        if !inner.views.get(key).is_some_and(|v| !v.closed) {
            reply(Err(format!("no add-in page {key}")), gridcraft_ui_egui::monotonic_ms());
            return None;
        }
        let Some((id, wrapped)) = inner.evals.start(key, script, reply) else { return None };
        if let Some(v) = inner.views.get_mut(key)
            && v.scripts.len() < 10_000
        {
            v.scripts.push(wrapped);
        }
        Some(id)
    }
    fn cancel_eval(&mut self, _key: &str, id: u64) {
        self.0.borrow_mut().evals.cancel(id);
    }
    fn unavailable(&self) -> Option<String> {
        self.0
            .borrow()
            .library
            .is_none()
            .then(|| "Office add-ins can't start: the Office.js build is missing next to the app (run `cargo xtask office-js`).".to_string())
    }
    fn reply(&mut self, key: &str, json: &str) {
        self.call(key, "__craftOfficeReply", json);
    }
    fn call(&mut self, key: &str, entry: &str, json: &str) {
        // Only the library's entry points: the name is spliced into the script.
        if !entry.starts_with("__craftOffice") || !entry.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return;
        }
        if let Some(v) = self.0.borrow_mut().views.get_mut(key)
            && v.scripts.len() < 10_000
        {
            v.scripts.push(call(entry, json));
        }
    }
}

thread_local! {
    // The app's handle on the host whose other handle is in `Services::office` (web views are
    // made on the UI thread).
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

/// The host for `Services::office`; the app keeps a handle for [`flush`].
pub fn service() -> Box<dyn OfficeHost> {
    let host = Host::new();
    HOST.with(|h| *h.borrow_mut() = Some(host.clone()));
    Box::new(host)
}

/// Once a frame, after the UI: the web views follow the panes.
pub fn flush(window: &impl HasWindowHandle, ctx: &egui::Context) {
    HOST.with(|h| {
        if let Some(host) = h.borrow().as_ref() {
            host.flush(window, ctx);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pane_stays_on_its_own_origin() {
        let origin = super::https_origin("https://addin.example/taskpane.html?x=1#y").unwrap();
        assert_eq!(origin, "https://addin.example");
        assert!(super::allowed_navigation(&origin, "https://addin.example/other.html"));
        assert!(super::allowed_navigation(&origin, "https://addin.example:443/a"));
        assert!(super::allowed_navigation(&origin, "about:blank"));
        assert!(!super::allowed_navigation(&origin, "https://elsewhere.example/steal.html"));
        assert!(!super::allowed_navigation(&origin, "https://addin.example.evil.test/"));
        assert!(!super::allowed_navigation(&origin, "http://addin.example/"));
        assert!(!super::allowed_navigation(&origin, "file:///etc/passwd"));
    }

    #[test]
    fn origins_compare_after_canonicalizing_ports_and_ipv6() {
        let padded = super::https_origin("https://addin.example:00443/pane.html").unwrap();
        assert_eq!(padded, "https://addin.example");
        assert!(super::allowed_navigation(&padded, "https://addin.example/next"));
        assert_eq!(super::https_origin("https://[0:0:0:0:0:0:0:1]:443/x"), Some("https://[::1]".into()));
        assert!(super::allowed_navigation("https://[::1]", "https://[0:0:0:0:0:0:0:1]/next"));
        assert_eq!(super::https_origin("https://addin.example:08443/x"), Some("https://addin.example:8443".into()));
        assert_ne!(super::https_origin("https://addin.example:8443/x"), super::https_origin("https://addin.example/x"));
    }

    #[test]
    fn only_https_urls_have_a_pane_origin() {
        assert_eq!(super::https_origin("https://a.example:8443/x"), Some("https://a.example:8443".into()));
        // Host case is not part of an origin: the manifest's spelling matches the web view's.
        assert_eq!(super::https_origin("https://Addin.Example/TaskPane.html"), Some("https://addin.example".into()));
        assert!(super::allowed_navigation("https://addin.example", "https://ADDIN.example/next"));
        assert_eq!(super::https_origin("http://a.example/x"), None);
        assert_eq!(super::https_origin("https:///x"), None);
        assert_eq!(super::https_origin("about:blank"), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn office_js_hosts_resolve_to_nothing_on_windows() {
        let args = super::browser_args();
        assert!(args.starts_with("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(args.contains("MAP officeapis.public.onecdn.static.microsoft ~NOTFOUND"), "{args}");
    }

    #[test]
    fn navigation_events_follow_new_documents_including_a_return_to_the_start_url() {
        let initial = std::cell::Cell::new(true);
        assert!(!super::new_document(&initial, "https://a.example/pane", "https://a.example/pane"), "the initial load is not a navigation");
        assert!(super::new_document(&initial, "https://a.example/pane", "https://a.example/b"), "another page is a new document");
        assert!(super::new_document(&initial, "https://a.example/pane", "https://a.example/pane"), "returning to the start URL is a new document");
        // If the web view does not call the handler for its initial load, the first real
        // navigation is still reported.
        let initial = std::cell::Cell::new(true);
        assert!(super::new_document(&initial, "https://a.example/pane", "https://a.example/b"));
        assert!(super::new_document(&initial, "https://a.example/pane", "https://a.example/pane"));
    }

    #[test]
    fn pane_bounds_follow_scales_below_one() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(340.0, 200.0));
        let small = super::view_bounds(rect, 0.75);
        let physical = |p: wry::dpi::Position| match p {
            wry::dpi::Position::Physical(p) => (p.x, p.y),
            wry::dpi::Position::Logical(_) => panic!("view bounds are physical"),
        };
        let size = |s: wry::dpi::Size| match s {
            wry::dpi::Size::Physical(s) => (s.width, s.height),
            wry::dpi::Size::Logical(_) => panic!("view bounds are physical"),
        };
        assert_eq!(physical(small.position), (75, 38));
        assert_eq!(size(small.size), (255, 150));
        let large = super::view_bounds(rect, 1.5);
        assert_eq!(physical(large.position), (150, 75));
        assert_eq!(size(large.size), (510, 300));
    }

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(&[0, 255, 128, 7]), "AP+ABw==");
        assert_eq!(super::call("f", "a\"b"), "globalThis.f && globalThis.f(\"a\\\"b\");");
    }
}
