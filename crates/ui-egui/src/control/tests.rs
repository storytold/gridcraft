use super::*;

fn sample() -> Vec<Json> {
    vec![
        json!({"id": "home.borders", "label": "Borders", "menu": ["Home", "Font"]}),
        json!({"id": "home.bold", "label": "Bold", "menu": ["Home", "Font"]}),
        json!({"id": "ui.ribbonTab", "label": "Ribbon Tab", "enabled": true, "ui": true}),
    ]
}

fn ids(v: &[Json]) -> Vec<&str> {
    v.iter().filter_map(|c| c.get("id").and_then(Json::as_str)).collect()
}

#[test]
fn search_filters_case_insensitively() {
    assert_eq!(ids(&filter_commands(sample(), Some("border"))), ["home.borders"]);
    assert_eq!(filter_commands(sample(), Some("BORDER")), filter_commands(sample(), Some("border")));
    assert_eq!(ids(&filter_commands(sample(), Some("ribbon"))), ["ui.ribbonTab"]);
    assert_eq!(ids(&filter_commands(sample(), Some("font"))), ["home.borders", "home.bold"]);
    assert!(filter_commands(sample(), Some("catalog_no_match_7391")).is_empty());
    assert_eq!(filter_commands(sample(), None).len(), 3);
}

fn test_app() -> SheetApp {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    SheetApp::new(session, crate::Services::default())
}

#[test]
/// Checks that oversized click/drag counts are refused without changing already queued batches, that queued input counts toward the budget, and that normal gestures still queue fully.
fn oversized_pointer_requests_are_refused_and_leave_the_queue_alone() {
    let mut app = test_app();
    let p = egui::pos2(20.0, 20.0);
    let m = egui::Modifiers::NONE;
    let btn = egui::PointerButton::Primary;
    assert!(push_click(&mut app, p, btn, 2, m).is_ok());
    assert_eq!(app.synthetic.iter().map(Vec::len).sum::<usize>(), 5);
    assert!(push_click(&mut app, p, btn, u32::MAX, m).is_err());
    assert!(push_drag(&mut app, p, p, usize::MAX, m).is_err());
    assert!(push_drag(&mut app, p, p, MAX_QUEUED_SYNTHETIC_EVENTS, m).is_err());
    assert_eq!(app.synthetic.len(), 2);
    assert_eq!(app.synthetic.iter().map(Vec::len).sum::<usize>(), 5);
    // Already queued input counts toward the budget.
    assert!(push_click(&mut app, p, btn, (MAX_QUEUED_SYNTHETIC_EVENTS / 2) as u32, m).is_err());
    assert_eq!(app.synthetic.len(), 2);
    // Normal requests still queue in full.
    assert!(push_drag(&mut app, p, p + egui::vec2(40.0, 40.0), 3, m).is_ok());
    assert_eq!(app.synthetic.len(), 8);
}

#[test]
fn print_command_discovery_documents_settings_and_submission() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, crate::Services::default());
    let Outcome::Done(reply) = handle(&mut app, &egui::Context::default(), "engine.commands", &json!({"search":"print"})) else {
        panic!("command discovery must return immediately");
    };
    assert_eq!(reply["ok"], true);
    let commands = reply["result"].as_array().unwrap();
    for (id, expected_docs) in [
        ("ui.printSettings", &["copies", "duplex", "refresh", "discovering", "status", "detail"][..]),
        ("ui.printSubmit", &["file.print", "pagination", "pending", "without opening a dialog"][..]),
    ] {
        let command = commands.iter().find(|command| command["id"] == id).unwrap();
        assert_eq!(command["ui"], true);
        let docs = command["params"].as_str().unwrap();
        for expected in expected_docs {
            assert!(docs.contains(expected), "{id}: missing {expected}");
        }
    }
    assert!(!app.printing.busy(), "discovery must not submit a job");
    assert!(app.backstage.is_none(), "discovery must not open settings");
}

#[test]
fn language_command_docs_list_every_language() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, crate::Services::default());
    let Outcome::Done(reply) = handle(&mut app, &egui::Context::default(), "engine.commands", &json!({"search":"language"})) else {
        panic!("command discovery must return immediately");
    };
    let commands = reply["result"].as_array().unwrap();
    let docs = commands.iter().find(|c| c["id"] == "app.language.set").unwrap()["params"].as_str().unwrap();
    for l in crate::i18n::Language::offered() {
        assert!(docs.contains(&format!("\"{}\"", l.code())), "app.language.set docs miss {:?}: {docs}", l.code());
    }
}
/// One headless UI pass. A test has no renderer to apply the font-atlas delta, so dropping
/// it is intentional (0.37 panics when a `TexturesDelta` is dropped unapplied).
fn ui_pass(ctx: &egui::Context, raw: egui::RawInput, f: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
    let mut out = ctx.run_ui(raw, f);
    out.textures_delta.clear();
    out
}

/// Returns an egui context initialized by one blank pass at `size` with an 8192-pixel texture limit.
fn sized_context(size: egui::Vec2) -> egui::Context {
    let ctx = egui::Context::default();
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), max_texture_side: Some(8192), ..Default::default() };
    let _ = ui_pass(&ctx, raw, |_| {});
    ctx
}

/// Returns blank raw input with a screen rect at `size` and an 8192-pixel texture limit.
fn raw_of(size: egui::Vec2) -> egui::RawInput {
    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), max_texture_side: Some(8192), ..Default::default() }
}

/// Extracts cloned `ViewportCommand::Screenshot` callbacks from a `FullOutput` for the context's viewport.
fn screenshot_callbacks(out: &egui::FullOutput, ctx: &egui::Context) -> Vec<egui::ScreenshotCallback> {
    out.viewport_output
        .get(&ctx.viewport_id())
        .map(|output| {
            output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::ViewportCommand::Screenshot(callback) => Some(callback.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// Run three settled passes with `raw` and return the callbacks issued in them.
fn issue_with(ctx: &egui::Context, app: &mut SheetApp, raw: egui::RawInput) -> Vec<egui::ScreenshotCallback> {
    let mut callbacks = Vec::new();
    for _ in 0..3 {
        let out = ui_pass(ctx, raw.clone(), |ui| issue_screenshots(app, ui.ctx()));
        callbacks.extend(screenshot_callbacks(&out, ctx));
    }
    callbacks
}

/// Returns a per-process temporary PNG path after removing any stale file at that path.
fn temp_png(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("gridcraft-shot-{name}-{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
/// Checks rounded physical pixels, expected/retained byte counts, the texture-axis cap, the no-size case and overflow refusal.
fn capture_geometry_reports_checked_capped_pixels() {
    let geometry = CaptureGeometry {
        viewport_id: egui::ViewportId::ROOT,
        viewport: Some(egui::vec2(800.0, 600.0)),
        pixels_per_point: 2.0,
        zoom: 1.0,
        max_texture_side: 4096,
        minimized: None,
        occluded: None,
        visible: None,
    };
    assert_eq!(geometry.expected_size(), Some([1600, 1200]));
    assert_eq!(geometry.expected_bytes(), Some(1600 * 1200 * 4));
    assert_eq!(geometry.retained_bytes(), Some(1601 * 1201 * 4), "one pixel of rounding per axis is reserved too");
    let capped = CaptureGeometry { max_texture_side: 1024, ..geometry };
    assert_eq!(capped.expected_size(), Some([1024, 1024]), "the surface limit caps both axes");
    let empty = CaptureGeometry { viewport: Some(egui::Vec2::ZERO), ..geometry };
    assert_eq!(empty.expected_size(), None, "a minimized window has no capturable size");
    assert_eq!(empty.retained_bytes(), None);
    let huge = CaptureGeometry { viewport: Some(egui::vec2(f32::MAX, f32::MAX)), ..geometry };
    assert_eq!(huge.expected_size(), None, "overflow is refused, not truncated");
}

#[test]
/// Checks that one request beyond `SCREENSHOT_MAX_REQUESTS` is rejected with its token while earlier requests stay queued and do not reply early.
fn screenshot_admission_stops_on_the_count_budget_without_evicting() {
    let ctx = sized_context(egui::vec2(800.0, 600.0));
    let mut app = test_app();
    let mut replies = Vec::new();
    for _ in 0..SCREENSHOT_MAX_REQUESTS {
        let (tx, rx) = std::sync::mpsc::channel();
        admit(&mut app, &ctx, None, tx, None);
        replies.push(rx);
    }
    assert_eq!(app.shots.requests.len(), SCREENSHOT_MAX_REQUESTS);
    assert!(replies.iter_mut().all(|r| r.try_recv().is_err()), "admitted requests do not reply early");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    let reply = rx.try_recv().expect("the over-count request is rejected");
    assert_eq!(reply["ok"], false);
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("limit 4")), "{reply}");
    assert!(reply["request"].as_u64().is_some(), "a rejection carries its request token: {reply}");
    assert_eq!(app.shots.requests.len(), SCREENSHOT_MAX_REQUESTS, "an earlier request is never evicted");
}

#[test]
/// Three roughly 100 MB path captures hit the aggregate byte limit; the third is rejected and only two requests remain.
fn screenshot_admission_stops_on_aggregate_bytes_before_the_count() {
    let ctx = sized_context(egui::vec2(5000.0, 5000.0));
    let mut app = test_app();
    let path = temp_png("aggregate").to_string_lossy().into_owned();
    let mut rejected = None;
    for _ in 0..3 {
        let (tx, rx) = std::sync::mpsc::channel();
        // A path capture (not base64) isolates the retained-image aggregate budget.
        admit(&mut app, &ctx, Some(path.clone()), tx, None);
        if let Ok(reply) = rx.try_recv() {
            rejected = Some(reply);
        }
    }
    let reply = rejected.expect("three 100 MB captures exceed the 256 MiB aggregate budget");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("aggregate limit")), "{reply}");
    assert_eq!(app.shots.requests.len(), 2);
}

#[test]
/// An unknown-size request reserves the placeholder, issues nothing while settling, then replies once on timeout and releases the reservation.
fn requests_without_a_size_stay_queued_and_time_out() {
    let ctx = sized_context(egui::Vec2::ZERO);
    let mut app = test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    assert!(rx.try_recv().is_err(), "an unknown size is queued, not refused with an overflow error");
    assert_eq!(app.shots.requests[0].bytes, UNKNOWN_CAPTURE_BYTES, "the largest possible image is reserved meanwhile");
    // Settling passes without a size neither issue nor fail the request.
    let callbacks = issue_with(&ctx, &mut app, raw_of(egui::Vec2::ZERO));
    assert!(callbacks.is_empty());
    assert!(!app.shots.requests[0].issued);
    assert!(rx.try_recv().is_err());
    app.shots.requests[0].deadline = 0.0;
    let _ = ui_pass(&ctx, raw_of(egui::Vec2::ZERO), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the size-less request times out once");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("capturable size")), "{reply}");
    assert_eq!(app.shots.reserved(), 0, "the placeholder reservation is released");
}

/// Counts `RequestPaintWhileHidden` commands in a logic output.
fn hidden_paints(out: &egui::LogicOutput) -> usize {
    out.viewport_commands.values().flatten().filter(|c| matches!(c, egui::ViewportCommand::RequestPaintWhileHidden)).count()
}

#[test]
/// A queued capture requests a hidden paint; once issued, the screenshot command supplies the paint itself.
fn a_queued_capture_requests_hidden_paint_until_it_is_issued() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let (tx, _rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    let queued = ctx.run_logic(&raw_of(egui::vec2(64.0, 48.0)), |ctx| app.logic(ctx));
    assert_eq!(hidden_paints(&queued), 1, "a queued capture needs a real `ui` pass");

    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    let issued = ctx.run_logic(&raw_of(egui::vec2(64.0, 48.0)), |ctx| app.logic(ctx));
    assert_eq!(hidden_paints(&issued), 0, "the issued Screenshot command paints the hidden window by itself");
}

#[test]
/// A minimized request stays queued without requesting hidden paints, because it cannot issue until restored.
fn a_minimized_capture_does_not_force_hidden_frames_while_it_waits() {
    let ctx = egui::Context::default();
    let mut app = test_app();
    let mut raw = raw_of(egui::vec2(800.0, 600.0));
    if let Some(v) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
        v.inner_rect = None;
        v.minimized = Some(true);
    }
    app.raw_input_hook(&ctx, &mut raw);
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    assert!(rx.try_recv().is_err());
    let waited = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    assert_eq!(hidden_paints(&waited), 0, "a minimized request cannot issue until it is restored");
    app.shots.cancel_all();
}

#[test]
/// The real app harness issues exactly one callback, replies once with the token and dimensions, and releases the reservation.
fn one_admitted_capture_issues_one_callback_and_replies_once() {
    use egui_kittest::kittest::Queryable as _;

    let mut app = test_app();
    app.use_prepared_fonts();
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx);
            ctx.set_fonts(crate::theme::pinned_font_definitions());
            crate::theme::apply(ctx, false);
        })
        // This test completes the callback itself. Keep the real app/AccessKit tree, but
        // do not let kittest's automatic screenshot handling initialize a GPU renderer.
        .renderer(egui_kittest::LazyRenderer::Uninitialized { textures_delta: Default::default(), builder: None })
        .build_ui_state(
            |ui, app: &mut SheetApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    assert!(h.query_by_label("Name Box").is_some(), "the capture fixture draws the real app, not an empty tree");
    h.check_accessibility();

    let ctx = h.ctx.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(h.state_mut(), &ctx, None, tx, None);
    let token = h.state().shots.requests[0].token;
    h.state_mut().shots.requests[0].ready_at = 0.0;
    let mut callbacks = Vec::new();
    for _ in 0..3 {
        h.step();
        callbacks.extend(screenshot_callbacks(h.output(), &ctx));
    }
    assert_eq!(callbacks.len(), 1, "the settled request is issued once");
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([900, 700], egui::Color32::RED)));
    h.step(); // the real logic drains the callback and the UI repaints
    h.check_accessibility();
    assert!(h.query_by_label("Name Box").is_some(), "the app tree survives callback drain and repaint");
    let reply = rx.try_recv().expect("the drain replies once");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["width"], 900);
    assert_eq!(reply["result"]["height"], 700);
    assert_eq!(reply["request"].as_u64(), Some(token), "the reply names its request");
    assert!(rx.try_recv().is_err(), "a completed slot is taken exactly once");
    assert_eq!(h.state().shots.reserved(), 0, "the reservation is released after the reply");
}

#[test]
/// Completing callbacks in reverse order replies on each matching token/path and writes each request's own pixels.
fn out_of_order_completions_reply_on_their_own_request() {
    let ctx = sized_context(egui::vec2(8.0, 8.0));
    let mut app = test_app();
    let p1 = temp_png("order-1");
    let p2 = temp_png("order-2");
    let (tx1, rx1) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(p1.to_string_lossy().into_owned()), tx1, None);
    let token1 = app.shots.requests[0].token;
    let (tx2, rx2) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(p2.to_string_lossy().into_owned()), tx2, None);
    let token2 = app.shots.requests[1].token;
    for request in &mut app.shots.requests {
        request.ready_at = 0.0;
    }
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 2, "one callback per admitted request");
    // Complete the second request first: slots, not callback order, carry the result.
    callbacks[1].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([8, 8], egui::Color32::BLUE)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let second = rx2.try_recv().expect("the second request gets its own reply");
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["request"].as_u64(), Some(token2));
    assert_eq!(second["result"]["path"].as_str(), Some(p2.to_string_lossy().as_ref()));
    assert!(!p1.exists(), "the unfinished request has not written anything");
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([8, 8], egui::Color32::RED)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let first = rx1.try_recv().expect("the first request gets its own reply");
    assert_eq!(first["request"].as_u64(), Some(token1));
    assert_eq!(first["result"]["path"].as_str(), Some(p1.to_string_lossy().as_ref()));
    assert_ne!(std::fs::read(&p1).unwrap(), std::fs::read(&p2).unwrap(), "each reply carries its own pixels");
    let _ = std::fs::remove_file(&p1);
    let _ = std::fs::remove_file(&p2);
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// An expired request replies once with a timeout, writes no file and releases its reservation.
fn a_timed_out_capture_replies_once_and_never_writes() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let path = temp_png("timeout");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    app.shots.requests[0].deadline = 0.0;
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the timeout replies");
    assert_eq!(reply["ok"], false);
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("timeout")), "{reply}");
    assert!(!path.exists(), "a timed-out capture never writes a file");
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    assert!(rx.try_recv().is_err(), "a timeout is reported once");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// A valid image that completes after its deadline gets one timeout reply and is not written.
fn a_capture_completed_after_its_deadline_writes_nothing() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let path = temp_png("late");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    let token = app.shots.requests[0].token;
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    // The deadline passes while the callback is outstanding; the image arrives afterwards.
    app.shots.requests[0].deadline = 0.0;
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([64, 48], egui::Color32::RED)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the late completion gets one timeout reply");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("timeout")), "{reply}");
    assert_eq!(reply["request"].as_u64(), Some(token));
    assert!(!path.exists(), "a capture that completed after its deadline never writes a file");
    assert!(rx.try_recv().is_err(), "the late image is reported once");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Cancelling a request does not reply; a later callback for it is ignored and writes nothing.
fn a_callback_after_the_request_is_removed_is_inert() {
    let ctx = sized_context(egui::vec2(32.0, 24.0));
    let mut app = test_app();
    let path = temp_png("removed");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    app.shots.cancel_all();
    assert!(rx.try_recv().is_err(), "cancelling a request does not reply");
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([32, 24], egui::Color32::RED)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    assert!(rx.try_recv().is_err(), "a callback for a removed request is inert");
    assert!(!path.exists());
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// The first issuance adopts a new geometry, updates the epoch and reservation, spends no retry, and the capture then succeeds.
fn a_resize_between_admission_and_issuance_does_not_cost_a_retry() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let admitted_epoch = app.shots.requests[0].epoch;
    let resized = raw_of(egui::vec2(32.0, 24.0));
    let callbacks = issue_with(&ctx, &mut app, resized.clone());
    assert_eq!(callbacks.len(), 1);
    let request = &app.shots.requests[0];
    assert_eq!(request.retries, 0, "the first issuance adopts the current geometry instead of spending a retry");
    assert_eq!(request.geometry.viewport, Some(egui::vec2(32.0, 24.0)));
    assert_eq!(request.expected, Some([32, 24]));
    assert_eq!(request.bytes, 33 * 25 * 4);
    assert!(request.epoch > admitted_epoch, "issuance records the new epoch together with the geometry");
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([32, 24], egui::Color32::RED)));
    let _ = ui_pass(&ctx, resized, |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the once-issued capture replies");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// The reservation is the largest accepted rounded image (11×9×4 bytes for a 10×8 viewport), and that image is accepted.
fn the_retained_reservation_is_the_slot_bound() {
    let ctx = sized_context(egui::vec2(10.0, 8.0));
    let mut app = test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    // validate_image accepts one pixel of rounding per axis: an 11x9 image is the largest.
    assert_eq!(app.shots.requests[0].bytes, 11 * 9 * 4);
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([11, 9], egui::Color32::RED)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the rounded image is accepted");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["width"], 11);
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Oversized images retry within the bounded budget, never write, then report the per-image limit, while the valid peer is written.
fn an_image_beyond_the_reservation_is_released_without_writing() {
    let ctx = sized_context(egui::vec2(10.0, 8.0));
    let mut app = test_app();
    let p1 = temp_png("over-1");
    let p2 = temp_png("over-2");
    let (tx1, rx1) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(p1.to_string_lossy().into_owned()), tx1, None);
    let (tx2, rx2) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(p2.to_string_lossy().into_owned()), tx2, None);
    for request in &mut app.shots.requests {
        request.ready_at = 0.0;
    }
    assert_eq!(app.shots.reserved(), 2 * 11 * 9 * 4);
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 2);
    // The slot refuses an image over the reservation instead of retaining bytes beyond it.
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([12, 9], egui::Color32::RED)));
    // The other request completes with valid pixels.
    callbacks[1].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([10, 8], egui::Color32::BLUE)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    // A larger image can be a genuine resize, so it receives the same bounded retries as
    // a smaller one. Each oversized callback is released and never written while retrying.
    for attempt in 1..=SCREENSHOT_MAX_RETRIES {
        assert_eq!(app.shots.requests[0].retries, attempt);
        assert!(rx1.try_recv().is_err(), "retry {attempt} has not replied early");
        assert!(!p1.exists(), "oversized pixels are never written on retry {attempt}");
        let callbacks = issue_with(&ctx, &mut app, raw_of(egui::vec2(10.0, 8.0)));
        assert_eq!(callbacks.len(), 1, "the other valid request is already complete");
        callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([12, 9], egui::Color32::RED)));
        let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    }
    let refused = rx1.try_recv().expect("the oversized image is reported after bounded retries");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["error"].as_str().is_some_and(|e| e.contains("per-image limit")), "{refused}");
    assert!(!p1.exists());
    let accepted = rx2.try_recv().expect("the valid image is written");
    assert_eq!(accepted["ok"], true, "{accepted}");
    let _ = std::fs::remove_file(&p2);
    assert_eq!(app.shots.reserved(), 0, "both reservations are released");
}

#[test]
/// Two `ui` calls in one pass count as one settling frame, and a pass that requests a discard is not counted; only its rerun counts.
fn settling_counts_one_real_pass_and_skips_a_discarded_one() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let (tx, _rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    // Two `ui` calls in one pass are one settling frame.
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| {
        issue_screenshots(&mut app, ui.ctx());
        issue_screenshots(&mut app, ui.ctx());
    });
    assert_eq!(app.shots.requests[0].frames, 1);
    // A pass that already asked to be discarded does not count, even though `run_ui` repeats it.
    let mut asked = false;
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| {
        if !asked {
            asked = true;
            ui.ctx().request_discard("settling test");
        }
        issue_screenshots(&mut app, ui.ctx());
    });
    assert_eq!(app.shots.requests[0].frames, 2, "only the rerun (real) pass counted");
}

#[test]
/// Issuance survives a discard requested after it, the image is written once, and a duplicate callback completion is inert.
fn a_discard_requested_after_issuance_still_issues_and_writes_once() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let path = temp_png("discard-after-issue");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let mut asked = false;
    let mut callbacks = Vec::new();
    for _ in 0..3 {
        let out = ui_pass(&ctx, egui::RawInput::default(), |ui| {
            issue_screenshots(&mut app, ui.ctx());
            if !asked && app.shots.requests.first().is_some_and(|r| r.issued) {
                asked = true;
                ui.ctx().request_discard("discard after screenshot issuance");
            }
        });
        callbacks.extend(screenshot_callbacks(&out, &ctx));
    }
    assert!(asked, "the test requested a discard after issuance");
    assert_eq!(callbacks.len(), 1, "issuance happens exactly once across the discard repeat");
    let image = std::sync::Arc::new(egui::ColorImage::filled([64, 48], egui::Color32::RED));
    callbacks[0].clone().complete(image.clone());
    callbacks[0].clone().complete(image);
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the discarded pass still delivers one reply");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(path.exists(), "the image is written exactly once");
    assert!(rx.try_recv().is_err(), "a second completion of the same callback is inert");
    let _ = std::fs::remove_file(&path);
}

#[test]
/// A grow-resize spends one retry, reissues at the new size and then accepts the new image.
fn an_image_larger_than_the_reservation_retries_like_a_smaller_one() {
    let ctx = sized_context(egui::vec2(10.0, 8.0));
    let mut app = test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);

    // The surface grew by two pixels while the image was outstanding. The slot's reservation
    // refuses the larger image before `validate_image`; drain must retry at the new geometry
    // instead of failing because the resize went in this direction.
    let mut grown = raw_of(egui::vec2(20.0, 16.0));
    app.raw_input_hook(&ctx, &mut grown);
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([12, 9], egui::Color32::RED)));
    let _ = ctx.run_logic(&grown, |ctx| app.logic(ctx));
    let request = &app.shots.requests[0];
    assert_eq!(request.retries, 1, "the slot's per-image refusal spends one retry, not a failure");
    assert!(!request.issued);
    assert_eq!(request.geometry.viewport, Some(egui::vec2(20.0, 16.0)));
    assert!(rx.try_recv().is_err(), "a retried capture does not reply yet");

    let callbacks = issue_with(&ctx, &mut app, raw_of(egui::vec2(20.0, 16.0)));
    assert_eq!(callbacks.len(), 1);
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([20, 16], egui::Color32::BLUE)));
    let _ = ui_pass(&ctx, raw_of(egui::vec2(20.0, 16.0)), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the retried capture replies");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Minimize retries reserve unknown-size bytes; only two fit the aggregate budget and stay queued (the rest are reported), and the survivors write after restore.
fn a_minimize_retry_without_a_size_still_checks_the_aggregate_budget() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let mut paths = Vec::new();
    let mut receivers = Vec::new();
    for n in 0..SCREENSHOT_MAX_REQUESTS {
        let path = temp_png(&format!("minimize-retry-{n}"));
        let (tx, rx) = std::sync::mpsc::channel();
        // A path capture isolates the retained-image aggregate budget.
        admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
        paths.push(path);
        receivers.push(rx);
    }
    for request in &mut app.shots.requests {
        request.ready_at = 0.0;
    }
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), SCREENSHOT_MAX_REQUESTS, "four path captures fit every budget");
    assert_eq!(app.shots.reserved(), SCREENSHOT_MAX_REQUESTS * 65 * 49 * 4);

    // The window is minimized with every capture outstanding. The drain retries each one
    // against the new surface generation, which has no capturable size, so every retry
    // reserves UNKNOWN_CAPTURE_BYTES. Only two unknown-size reservations fit the aggregate
    // limit; the rest must be reported instead of inflating `reserved()` over the budget.
    let mut minimized = raw_of(egui::vec2(64.0, 48.0));
    if let Some(viewport) = minimized.viewports.get_mut(&egui::ViewportId::ROOT) {
        viewport.inner_rect = None;
        viewport.minimized = Some(true);
    }
    app.raw_input_hook(&ctx, &mut minimized);
    let image = std::sync::Arc::new(egui::ColorImage::filled([64, 48], egui::Color32::RED));
    for callback in &callbacks {
        callback.clone().complete(image.clone());
    }
    let _ = ctx.run_logic(&minimized, |ctx| app.logic(ctx));

    assert!(
        app.shots.reserved() <= SCREENSHOT_MAX_AGGREGATE_BYTES,
        "size-less retries reserved {} bytes, over the {SCREENSHOT_MAX_AGGREGATE_BYTES}-byte aggregate limit",
        app.shots.reserved()
    );
    let rejected: Vec<Json> = receivers.iter_mut().filter_map(|rx| rx.try_recv().ok()).collect();
    assert_eq!(rejected.len(), 2, "two unknown-size retries no longer fit the aggregate budget");
    assert!(rejected.iter().all(|reply| reply["error"].as_str().is_some_and(|e| e.contains("aggregate limit"))), "{rejected:?}");
    assert_eq!(app.shots.requests.len(), 2, "the two fitting retries stay queued");
    assert!(app.shots.requests.iter().all(|r| !r.issued && r.expected.is_none() && r.bytes == UNKNOWN_CAPTURE_BYTES));
    assert!(receivers.iter_mut().all(|rx| rx.try_recv().is_err()), "the surviving retries wait for the restore");

    // Restoring re-issues only the surviving requests at the real size; both fit because the
    // over-reserved retries were rejected rather than kept.
    let mut restored = raw_of(egui::vec2(64.0, 48.0));
    if let Some(viewport) = restored.viewports.get_mut(&egui::ViewportId::ROOT) {
        viewport.inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64.0, 48.0)));
        viewport.minimized = Some(false);
        viewport.occluded = Some(false);
    }
    app.raw_input_hook(&ctx, &mut restored);
    let callbacks = issue_with(&ctx, &mut app, restored.clone());
    assert_eq!(callbacks.len(), 2, "the surviving requests issue on restore");
    for callback in &callbacks {
        callback.clone().complete(image.clone());
    }
    let _ = ctx.run_logic(&restored, |ctx| app.logic(ctx));

    let mut delivered = 0;
    for rx in &mut receivers {
        if let Ok(reply) = rx.try_recv() {
            assert_eq!(reply["ok"], true, "{reply}");
            delivered += 1;
        }
    }
    assert_eq!(delivered, 2, "the two surviving captures reply once each");
    let written = paths.iter().filter(|path| path.exists()).count();
    assert_eq!(written, 2, "only the surviving captures write their image");
    for path in &paths {
        let _ = std::fs::remove_file(path);
    }
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Fresh hidden viewport geometry invalidates the old image, spends one retry, and the reissued image succeeds.
fn a_hidden_resize_rejects_an_image_issued_before_it_and_reissues() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([64, 48], egui::Color32::RED)));

    // A hidden tick carries the resize in `RawInput::viewports`; the last UI pass still says
    // 64x48, so only the fresh viewport info lets the drain see the change.
    let hidden = || {
        let mut raw = raw_of(egui::vec2(64.0, 48.0));
        if let Some(viewport) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(32.0, 400.0)));
            viewport.native_pixels_per_point = Some(1.0);
        }
        raw
    };
    let _ = ctx.run_logic(&hidden(), |ctx| app.logic(ctx));
    let request = &app.shots.requests[0];
    assert!(!request.issued, "the image captured before the hidden resize is not accepted");
    assert_eq!(request.retries, 1);
    assert_eq!(request.geometry.viewport, Some(egui::vec2(32.0, 400.0)));
    assert!(rx.try_recv().is_err(), "a retried capture does not reply yet");

    // The next real pass issues against the new size and its image is accepted.
    let resized = raw_of(egui::vec2(32.0, 24.0));
    let callbacks = issue_with(&ctx, &mut app, resized.clone());
    assert_eq!(callbacks.len(), 1, "the retry is issued once against the current geometry");
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([32, 24], egui::Color32::BLUE)));
    let _ = ui_pass(&ctx, resized, |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the retried capture replies");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Draining four completed captures replies to all of them and permits a new admission.
fn a_drained_capture_frees_its_slot_for_the_next_admission() {
    let ctx = sized_context(egui::vec2(8.0, 8.0));
    let mut app = test_app();
    let mut receivers = Vec::new();
    for _ in 0..SCREENSHOT_MAX_REQUESTS {
        let (tx, rx) = std::sync::mpsc::channel();
        admit(&mut app, &ctx, None, tx, None);
        receivers.push(rx);
    }
    for request in &mut app.shots.requests {
        request.ready_at = 0.0;
    }
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    for callback in &callbacks {
        callback.clone().complete(std::sync::Arc::new(egui::ColorImage::filled([8, 8], egui::Color32::GREEN)));
    }
    assert_eq!(app.shots.requests.len(), SCREENSHOT_MAX_REQUESTS);
    // Draining before admitting is what `logic` does: completed requests release first.
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    assert_eq!(app.shots.requests.len(), 0);
    assert!(receivers.iter_mut().all(|rx| rx.try_recv().is_ok()));
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    assert!(rx.try_recv().is_err(), "a new request is admitted once the drained slots are free");
    assert_eq!(app.shots.requests.len(), 1);
}

#[test]
/// Uses `screen_rect` when `inner_rect` is absent, applies native scale times zoom, and advances the epoch on a hidden resize.
fn raw_input_geometry_uses_screen_rect_when_inner_rect_is_absent() {
    // Wayland always omits `inner_rect`; the fresh `RawInput::screen_rect` is the only size.
    let ctx = sized_context(egui::vec2(800.0, 600.0));
    let mut app = test_app();
    let mut raw = raw_of(egui::vec2(1280.0, 720.0));
    if let Some(v) = raw.viewports.get_mut(&egui::ViewportId::ROOT) {
        v.inner_rect = None;
        v.native_pixels_per_point = Some(2.0);
        v.minimized = Some(false);
        v.occluded = Some(false);
    }
    app.raw_input_hook(&ctx, &mut raw);
    let geo = app.capture_geometry.expect("the raw frame records its geometry");
    assert_eq!(geo.viewport, Some(egui::vec2(1280.0, 720.0)));
    assert_eq!(geo.pixels_per_point, 2.0, "native scale times zoom");
    assert_eq!(geo.expected_size(), Some([2560, 1440]));

    let epoch = app.capture_epoch;
    // A hidden resize lands on a logic-only tick: no UI pass ran, but the raw frame is fresh.
    let mut hidden = raw_of(egui::vec2(640.0, 480.0));
    if let Some(v) = hidden.viewports.get_mut(&egui::ViewportId::ROOT) {
        v.inner_rect = None;
        v.native_pixels_per_point = Some(2.0);
        v.minimized = Some(false);
        v.occluded = Some(true);
    }
    app.raw_input_hook(&ctx, &mut hidden);
    let _ = ctx.run_logic(&hidden, |ctx| app.logic(ctx));
    assert!(app.capture_epoch > epoch, "a hidden resize is a new epoch");
    assert_eq!(app.capture_geometry.expect("geometry").viewport, Some(egui::vec2(640.0, 480.0)));
}

#[test]
/// Minimized geometry has no size and reserves unknown bytes; restoring at the same size still changes the epoch.
fn minimized_geometry_has_no_size_and_restore_bumps_the_epoch() {
    let ctx = egui::Context::default();
    let mut app = test_app();
    let mut minimized = raw_of(egui::vec2(800.0, 600.0));
    if let Some(v) = minimized.viewports.get_mut(&egui::ViewportId::ROOT) {
        v.inner_rect = None;
        v.minimized = Some(true);
    }
    app.raw_input_hook(&ctx, &mut minimized);
    let geo = app.capture_geometry.expect("recorded");
    assert_eq!(geo.viewport, None, "a minimized window has no capturable size");
    assert_eq!(geo.visible, Some(false));

    // Admission while minimized reserves the unknown-size maximum and waits.
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    assert_eq!(app.shots.requests[0].bytes, UNKNOWN_CAPTURE_BYTES);
    assert!(rx.try_recv().is_err());
    let epoch = app.capture_epoch;

    // Restoring at the same logical size is still a new surface generation.
    let mut restored = raw_of(egui::vec2(800.0, 600.0));
    if let Some(v) = restored.viewports.get_mut(&egui::ViewportId::ROOT) {
        v.inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
        v.minimized = Some(false);
        v.occluded = Some(false);
    }
    app.raw_input_hook(&ctx, &mut restored);
    assert!(app.capture_epoch > epoch, "minimize/restore at the same size changes the epoch");
    assert_eq!(app.capture_geometry.expect("geometry").viewport, Some(egui::vec2(800.0, 600.0)));
    app.shots.cancel_all();
}

#[test]
/// Switching documents before issuance cancels the request once with a document-changed error and writes nothing.
fn a_document_switch_before_issuance_cancels_without_writing() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let path = temp_png("doc-queued");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let admitted = app.shots.requests[0].document;
    assert!(app.run("file.new", json!({})).is_ok());
    assert_ne!(app.session.active().map(|d| d.uid), admitted, "the test switched documents");

    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert!(callbacks.is_empty(), "a capture for another document is never issued");
    let reply = rx.try_recv().expect("the queued request is cancelled once");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("document changed")), "{reply}");
    assert!(!path.exists(), "no pixels for the old document are written to its path");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Switching documents after issuance rejects the completed image once and writes nothing.
fn a_document_switch_after_issuance_rejects_the_completed_image() {
    let ctx = sized_context(egui::vec2(64.0, 48.0));
    let mut app = test_app();
    let path = temp_png("doc-issued");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    assert!(app.run("file.new", json!({})).is_ok());
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([64, 48], egui::Color32::RED)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the switched document is reported once");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("document changed")), "{reply}");
    assert!(!path.exists(), "a completion after a document switch never writes");
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// A request bound to another viewport is rejected once with a viewport error and writes nothing.
fn a_completion_for_another_viewport_is_rejected() {
    let ctx = sized_context(egui::vec2(32.0, 24.0));
    let mut app = test_app();
    let path = temp_png("viewport");
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx, None);
    app.shots.requests[0].ready_at = 0.0;
    let callbacks = issue_with(&ctx, &mut app, egui::RawInput::default());
    assert_eq!(callbacks.len(), 1);
    // A slot/request bound to a different viewport must not fill this one.
    app.shots.requests[0].viewport_id = egui::ViewportId::from_hash_of("other-window");
    callbacks[0].clone().complete(std::sync::Arc::new(egui::ColorImage::filled([32, 24], egui::Color32::RED)));
    let _ = ui_pass(&ctx, egui::RawInput::default(), |ui| drain_screenshots(&mut app, ui.ctx()));
    let reply = rx.try_recv().expect("the viewport mismatch is reported once");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("another viewport")), "{reply}");
    assert!(!path.exists());
    assert_eq!(app.shots.reserved(), 0);
}

#[test]
/// Accepts one-pixel rounding on a single axis, but rejects opposite-axis deviation, aspect distortion and more than one pixel of error.
fn validate_image_rejects_distortion_but_allows_one_pixel_rounding() {
    let image = |w: usize, h: usize| egui::ColorImage::filled([w, h], egui::Color32::RED);
    assert!(validate_image(&image(100, 100), [100, 100]).is_ok());
    assert!(validate_image(&image(101, 100), [100, 100]).is_ok(), "one pixel of rounding on one axis is legitimate");
    assert!(validate_image(&image(100, 101), [100, 100]).is_ok());
    assert!(validate_image(&image(101, 99), [100, 100]).is_err(), "independent per-axis tolerance must not accept a distorted image");
    assert!(validate_image(&image(99, 101), [100, 100]).is_err());
    assert!(validate_image(&image(102, 100), [100, 100]).is_err(), "more than one pixel per axis is a different surface");
}

#[test]
/// Checks the encoding working-set threshold, the base64 reply cap, and the retained-plus-encoding peak budget.
fn encoding_working_set_is_bounded_for_admitted_captures() {
    assert!(encoding_working_bytes([8191, 2048], false).expect("checked") <= SCREENSHOT_MAX_ENCODING_BYTES);
    assert!(encoding_working_bytes([8192, 8192], false).expect("checked") > SCREENSHOT_MAX_ENCODING_BYTES);
    assert!(encoding_working_bytes([4000, 3000], true).expect("checked") <= SCREENSHOT_MAX_ENCODING_BYTES);
    assert!(encoding_working_bytes([5000, 4000], true).expect("checked") > SCREENSHOT_MAX_ENCODING_BYTES);
    // The base64 reply itself is capped too, before the string exists.
    let png = png_worst_bytes(5000 * 4000 * 4, 4000).expect("checked");
    assert!(base64_len(png).expect("checked") > SCREENSHOT_MAX_BASE64_BYTES);
    // Retained requests plus one encoding working set are held to a hard peak.
    assert!(check_peak_budget(0, [64, 48], false).is_ok());
    assert!(check_peak_budget(SCREENSHOT_MAX_AGGREGATE_BYTES, [9000, 4096], false).is_err());
}

#[test]
/// An oversized base64 capture is refused with nothing reserved, while the same capture as a path is admitted.
fn base64_capture_over_the_encoding_budget_is_rejected_before_admission() {
    let ctx = sized_context(egui::vec2(5000.0, 4000.0));
    let mut app = test_app();
    let (tx, rx) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, None, tx, None);
    let reply = rx.try_recv().expect("an oversized base64 capture is refused at admission");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|e| e.contains("encoding") || e.contains("base64")), "the error names the encoding budget: {reply}");
    assert!(app.shots.requests.is_empty(), "a refused request reserves nothing");

    // The same capture as a file is admitted within the per-image and encoding budgets.
    let path = temp_png("encoding-path");
    let (tx2, rx2) = std::sync::mpsc::channel();
    admit(&mut app, &ctx, Some(path.to_string_lossy().into_owned()), tx2, None);
    assert!(rx2.try_recv().is_err(), "the path form is admitted");
    assert_eq!(app.shots.requests.len(), 1);
    app.shots.cancel_all();
}

#[test]
/// Oversized text, repeated maximum texts, keys and moves are refused without changing the queue, and the byte/event limits are both enforced.
fn synthetic_text_key_and_move_producers_honour_the_queue_budget() {
    let ctx = egui::Context::default();
    let mut app = test_app();
    // One oversized text event is refused before it is queued.
    let huge = "x".repeat(MAX_SYNTHETIC_TEXT_BYTES + 1);
    let Outcome::Done(reply) = handle(&mut app, &ctx, "ui.text", &json!({"text": huge})) else { panic!("ui.text returns immediately") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(app.synthetic.is_empty());

    // The byte budget stops repeated maximum-size texts; the queue is left unchanged.
    let max = "x".repeat(MAX_SYNTHETIC_TEXT_BYTES);
    let mut refused_at = None;
    for i in 0..64 {
        let Outcome::Done(reply) = handle(&mut app, &ctx, "ui.text", &json!({"text": max.clone()})) else { panic!("ui.text returns immediately") };
        if reply["ok"] == false {
            refused_at = Some((i, app.synthetic.len()));
            break;
        }
    }
    let (accepted, queued) = refused_at.expect("the synthetic byte budget is enforced");
    assert!(accepted > 0 && accepted < 64, "{accepted} texts fit");
    let Outcome::Done(reply) = handle(&mut app, &ctx, "ui.text", &json!({"text": max})) else { panic!("ui.text returns immediately") };
    assert_eq!(reply["ok"], false);
    assert_eq!(app.synthetic.len(), queued, "a refused text leaves the queue alone");

    // Event count: keys and moves use the same overall budget as pointer gestures.
    app.synthetic.clear();
    let pos = egui::pos2(1.0, 1.0);
    app.synthetic.push_back(vec![egui::Event::PointerMoved(pos); MAX_QUEUED_SYNTHETIC_EVENTS - 1]);
    let Outcome::Done(reply) = handle(&mut app, &ctx, "ui.key", &json!({"key":"enter"})) else { panic!("ui.key returns immediately") };
    assert_eq!(reply["ok"], false, "two key events do not fit in the last slot: {reply}");
    assert_eq!(app.synthetic.iter().map(Vec::len).sum::<usize>(), MAX_QUEUED_SYNTHETIC_EVENTS - 1);

    app.synthetic.clear();
    app.synthetic.push_back(vec![egui::Event::PointerMoved(pos); MAX_QUEUED_SYNTHETIC_EVENTS]);
    let Outcome::Done(reply) = handle(&mut app, &ctx, "ui.move", &json!({"x":2.0,"y":2.0})) else { panic!("ui.move returns immediately") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(app.synthetic.iter().map(Vec::len).sum::<usize>(), MAX_QUEUED_SYNTHETIC_EVENTS);
}

#[test]
fn python_ui_commands_are_listed() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, crate::Services::default());
    let Outcome::Done(reply) = handle(&mut app, &egui::Context::default(), "engine.commands", &json!({"search": "python"})) else {
        panic!("command discovery must return immediately");
    };
    let commands = reply["result"].as_array().cloned().unwrap_or_default();
    let listed = [("ui.pythonMode", "{on?: bool} (toggles without it) → {on}; a refused start is an error")];
    for (id, docs) in listed {
        let command = commands.iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("engine.commands lists {id}"));
        assert_eq!(command["ui"], true, "{id}");
        assert_eq!(command["params"], docs, "{id}");
    }
}

/// Runs `command` through the control channel, as one line of a batch: no frame runs after it.
fn execute(app: &mut SheetApp, ctx: &egui::Context, command: &str, params: Json) {
    let Outcome::Done(reply) = handle(app, ctx, "engine.execute", &json!({"command": command, "params": params})) else {
        panic!("{command} answers at once");
    };
    assert_eq!(reply["ok"], true, "{command}: {reply}");
}

fn inspected(app: &mut SheetApp, ctx: &egui::Context) -> Json {
    let Outcome::Done(reply) = handle(app, ctx, "ui.inspect", &json!({})) else { panic!("ui.inspect answers at once") };
    reply["result"].clone()
}

#[test]
fn a_python_draft_on_code_hidden_in_the_same_batch_shows_no_code() {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("python.set", json!({"cell": "B2", "code": "secret = 41\nsecret + 1"})).unwrap();
    session.execute("home.formatCells", json!({"range": "B2", "style": {"protection": {"hidden": true}}})).unwrap();
    session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut app = SheetApp::new(session, crate::Services::default());
    let ctx = egui::Context::default();
    execute(&mut app, &ctx, "ui.pythonMode", json!({"on": true}));
    let before = inspected(&mut app, &ctx);
    assert_eq!(before["editor"]["text"], "secret = 41\nsecret + 1", "unprotected, the draft shows its code");
    // Protected on the session itself, so no app command drops the draft first: `ui.inspect`
    // still leaves the code out, checked when it is called.
    app.session.execute("review.protectSheet", json!({})).unwrap();
    let after = inspected(&mut app, &ctx);
    assert!(app.editor.as_ref().is_some_and(|e| e.python), "the draft is still open");
    assert!(!after.to_string().contains("secret"), "{after}");
    assert_eq!(after["editor"]["text"], Json::Null);
    assert_eq!(after["editor"]["hidden"], true);
    // Out of Python mode the draft still holds the hidden cell's code.
    if let Some(e) = app.editor.as_mut() {
        e.leave_python();
    }
    assert!(app.editor.as_ref().is_some_and(|e| !e.python && e.text.contains("secret")), "an ordinary draft holds the code");
    let left = inspected(&mut app, &ctx);
    assert!(!left.to_string().contains("secret"), "{left}");
    assert_eq!(left["editor"]["hidden"], true);
}

/// Answers one control request that must answer at once with `ok`.
fn call(app: &mut SheetApp, ctx: &egui::Context, method: &str, params: Json) {
    let Outcome::Done(reply) = handle(app, ctx, method, &params) else { panic!("{method} answers at once") };
    assert_eq!(reply["ok"], true, "{method}: {reply}");
}

/// A Python draft of hidden code at B2 on Sheet1, protected after the draft opened, with an
/// unprotected sheet `Other` after it when `other` is set.
fn hidden_python_draft(other: bool) -> (SheetApp, egui::Context) {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("python.set", json!({"cell": "B2", "code": "secret = 41\nsecret + 1"})).unwrap();
    session.execute("home.formatCells", json!({"range": "B2", "style": {"protection": {"hidden": true}}})).unwrap();
    if other {
        session.execute("home.insertSheet", json!({"name": "Other", "before": 1})).unwrap();
        session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    }
    session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut app = SheetApp::new(session, crate::Services::default());
    let ctx = egui::Context::default();
    execute(&mut app, &ctx, "ui.pythonMode", json!({"on": true}));
    // On the session itself, so the draft stays open for `ui.inspect` to be checked against.
    app.session.execute("review.protectSheet", json!({})).unwrap();
    assert_eq!(inspected(&mut app, &ctx)["editor"]["hidden"], true, "hidden on its own sheet");
    (app, ctx)
}

#[test]
fn a_python_draft_shows_no_code_when_another_sheet_takes_its_index_in_the_same_batch() {
    let (mut app, ctx) = hidden_python_draft(false);
    // An unprotected sheet now sits at the draft's old index, in the same batch.
    app.session.execute("home.insertSheet", json!({"name": "New", "before": 0})).unwrap();
    let after = inspected(&mut app, &ctx);
    assert!(!after.to_string().contains("secret"), "{after}");
    assert_eq!(after["editor"]["text"], Json::Null);
    assert_eq!(after["editor"]["hidden"], true);
}

#[test]
fn a_python_draft_shows_no_code_once_its_sheet_is_deleted_in_the_same_batch() {
    let (mut app, ctx) = hidden_python_draft(true);
    // The draft's own sheet goes, and the unprotected `Other` takes its index.
    app.session.execute("home.deleteSheet", json!({"sheet": "Sheet1"})).unwrap();
    assert_eq!(app.session.active().map(|d| d.wb.sheets.len()), Some(1));
    let after = inspected(&mut app, &ctx);
    assert!(!after.to_string().contains("secret"), "{after}");
    assert_eq!(after["editor"]["hidden"], true);
    // The next app command (an undo that brings the protected sheet back) drops the draft, since
    // its code is hidden there; deleting a draft's sheet is covered by
    // `a_draft_whose_sheet_is_deleted_is_dropped_with_a_message`.
    execute(&mut app, &ctx, "edit.undo", json!({}));
    assert!(app.editor.is_none(), "the draft is dropped");
    assert_eq!(app.message.as_ref().map(|m| m.1.as_str()), Some(crate::app::DRAFT_CODE_HIDDEN));
    assert_eq!(inspected(&mut app, &ctx)["editor"], Json::Null);
}

/// Sheet `name`'s A1: its input text and whether it is a Python cell.
fn a1(app: &SheetApp, name: &str) -> Option<(String, bool)> {
    let d = app.session.active()?;
    let sh = d.wb.sheet(d.wb.sheet_index(name)?)?;
    sh.cell(gridcraft_engine::core::CellRef::new(0, 0)).map(|c| (c.input_text(), c.py.is_some()))
}

#[test]
fn a_draft_is_committed_on_its_own_sheet_after_a_sheet_is_inserted_before_it() {
    // An ordinary draft and a Python draft on Sheet1!A1, then a sheet inserted before Sheet1.
    for python in [false, true] {
        let mut app = test_app();
        let ctx = egui::Context::default();
        if python {
            execute(&mut app, &ctx, "ui.pythonMode", json!({"on": true}));
            call(&mut app, &ctx, "ui.edit.text", json!({"text": "1 + 1"}));
        } else {
            call(&mut app, &ctx, "ui.edit.begin", json!({"text": "42"}));
        }
        execute(&mut app, &ctx, "home.insertSheet", json!({"name": "New", "before": 0}));
        call(&mut app, &ctx, "ui.edit.commit", json!({"move": "none"}));
        assert!(app.editor.is_none(), "python {python}");
        assert_eq!(a1(&app, "New"), None, "python {python}: nothing lands on the inserted sheet");
        let got = a1(&app, "Sheet1");
        if python {
            assert_eq!(got.map(|g| g.1), Some(true), "the code lands on the draft's own sheet");
        } else {
            assert_eq!(got, Some(("42".to_string(), false)), "the entry lands on the draft's own sheet");
        }
    }
}

#[test]
fn a_draft_whose_sheet_is_deleted_is_dropped_with_a_message() {
    for python in [false, true] {
        let mut app = test_app();
        let ctx = egui::Context::default();
        execute(&mut app, &ctx, "home.insertSheet", json!({"name": "Other", "before": 1}));
        execute(&mut app, &ctx, "sheet.activate", json!({"sheet": 0}));
        if python {
            execute(&mut app, &ctx, "ui.pythonMode", json!({"on": true}));
            call(&mut app, &ctx, "ui.edit.text", json!({"text": "1 + 1"}));
        } else {
            call(&mut app, &ctx, "ui.edit.begin", json!({"text": "42"}));
        }
        execute(&mut app, &ctx, "home.deleteSheet", json!({"sheet": "Sheet1"}));
        // Dropped once the command is done, not left drawn on the sheet in its place.
        assert!(app.editor.is_none(), "python {python}: the draft is dropped");
        assert_eq!(inspected(&mut app, &ctx)["editor"], Json::Null, "python {python}");
        assert_eq!(a1(&app, "Other"), None, "python {python}: nothing lands on the sheet in its place");
        assert_eq!(app.message.as_ref().map(|m| m.1.as_str()), Some(crate::app::DRAFT_SHEET_GONE), "python {python}");
    }
}

#[test]
fn an_open_draft_follows_its_sheet_when_a_sheet_is_inserted_before_it() {
    for python in [false, true] {
        let mut app = test_app();
        let ctx = egui::Context::default();
        if python {
            execute(&mut app, &ctx, "ui.pythonMode", json!({"on": true}));
        } else {
            call(&mut app, &ctx, "ui.edit.begin", json!({"text": "=SUM("}));
        }
        if let Some(ed) = app.editor.as_mut() {
            ed.point_anchor = Some((0, gridcraft_engine::core::CellRef::parse("C3").unwrap()));
        }
        execute(&mut app, &ctx, "home.insertSheet", json!({"name": "Before", "before": 0}));
        let ed = app.editor.as_ref().expect("the draft stays open");
        assert_eq!(ed.sheet, 1, "python {python}: the draft is on Sheet1, now at index 1, so it is drawn there");
        assert_eq!(ed.point_anchor, None, "python {python}: the anchor's sheet index no longer names its sheet");
        // A rename changes no index: nothing is let go.
        if let Some(ed) = app.editor.as_mut() {
            ed.point_anchor = Some((1, gridcraft_engine::core::CellRef::parse("C3").unwrap()));
        }
        execute(&mut app, &ctx, "sheet.rename", json!({"sheet": "Before", "name": "First"}));
        assert!(app.editor.as_ref().is_some_and(|e| e.sheet == 1 && e.point_anchor.is_some()), "python {python}");
    }
}

#[test]
fn a_draft_of_python_code_that_protection_hides_is_dropped_with_a_message() {
    // In Python mode, and after leaving it (an ordinary draft of a Python cell's code).
    for leave in [false, true] {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        session.execute("python.set", json!({"cell": "B2", "code": "secret = 41"})).unwrap();
        session.execute("cell.set", json!({"cell": "C2", "input": "=1+1"})).unwrap();
        session.execute("home.formatCells", json!({"range": "B2:C2", "style": {"protection": {"hidden": true, "locked": false}}})).unwrap();
        session.execute("selection.set", json!({"cell": "B2"})).unwrap();
        let mut app = SheetApp::new(session, crate::Services::default());
        let ctx = egui::Context::default();
        execute(&mut app, &ctx, "ui.pythonMode", json!({"on": true}));
        if leave {
            execute(&mut app, &ctx, "ui.pythonMode", json!({"on": false}));
            assert!(app.editor.as_ref().is_some_and(|e| !e.python && e.text.contains("secret")), "an ordinary draft of the code");
        }
        execute(&mut app, &ctx, "review.protectSheet", json!({}));
        assert!(app.editor.is_none(), "leave {leave}: neither editor keeps hidden code on screen");
        assert_eq!(app.message.as_ref().map(|m| m.1.as_str()), Some(crate::app::DRAFT_CODE_HIDDEN), "leave {leave}");
        assert!(!inspected(&mut app, &ctx).to_string().contains("secret"));
    }
    // An ordinary formula draft on a hidden cell stays open, as on main.
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "C2", "input": "=1+1"})).unwrap();
    session.execute("home.formatCells", json!({"range": "C2", "style": {"protection": {"hidden": true, "locked": false}}})).unwrap();
    session.execute("selection.set", json!({"cell": "C2"})).unwrap();
    let mut app = SheetApp::new(session, crate::Services::default());
    let ctx = egui::Context::default();
    call(&mut app, &ctx, "ui.edit.begin", json!({"text": "=2+2"}));
    execute(&mut app, &ctx, "review.protectSheet", json!({}));
    assert!(app.editor.as_ref().is_some_and(|e| e.text == "=2+2"), "a formula draft is unchanged");
}

#[test]
fn a_draft_typed_over_a_hidden_python_cell_stays_open_through_commands() {
    // An unlocked, hidden Python cell on a protected sheet: typing replaces it, as in Excel. The
    // draft holds only what was typed, so a command neither drops it nor hides it from ui.inspect.
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("python.set", json!({"cell": "B2", "code": "secret = 41"})).unwrap();
    session.execute("home.formatCells", json!({"range": "B2", "style": {"protection": {"hidden": true, "locked": false}}})).unwrap();
    session.execute("review.protectSheet", json!({})).unwrap();
    session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut app = SheetApp::new(session, crate::Services::default());
    let ctx = egui::Context::default();
    call(&mut app, &ctx, "ui.edit.begin", json!({"text": "7"}));
    execute(&mut app, &ctx, "home.insertSheet", json!({"name": "Other", "before": 1}));
    assert!(app.editor.as_ref().is_some_and(|e| e.text == "7"), "the typed entry stays open");
    assert!(app.message.is_none(), "{:?}", app.message);
    let after = inspected(&mut app, &ctx);
    assert_eq!(after["editor"]["text"], "7");
    assert_eq!(after["editor"]["hidden"], false);
    call(&mut app, &ctx, "ui.edit.commit", json!({"move": "none"}));
    let b2 = app.session.active().and_then(|d| d.wb.sheet(0)).and_then(|sh| sh.cell(gridcraft_engine::core::CellRef::new(1, 1)).cloned());
    assert_eq!(b2.map(|c| (c.input_text(), c.py.is_some())), Some(("7".to_string(), false)), "the typed entry replaces the Python cell");
}

#[test]
fn python_mode_does_not_start_on_a_draft_typed_inside_a_spill() {
    // Typing on a spill child is an ordinary entry; switching that draft to Python mode would let
    // Ctrl+Enter write code into a cell another cell's result spills over, which every other way
    // into Python mode refuses.
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "A1", "input": "=SEQUENCE(3)"})).unwrap();
    session.execute("selection.set", json!({"cell": "A2"})).unwrap();
    let mut app = SheetApp::new(session, crate::Services::default());
    let ctx = egui::Context::default();
    call(&mut app, &ctx, "ui.edit.begin", json!({"text": "5"}));
    let Outcome::Done(reply) = handle(&mut app, &ctx, "engine.execute", &json!({"command": "ui.pythonMode", "params": {"on": true}})) else {
        panic!("ui.pythonMode answers at once");
    };
    assert_eq!(reply["ok"], false, "the start is refused: {reply}");
    assert!(app.editor.as_ref().is_some_and(|e| !e.python && e.text == "5"), "the draft stays an ordinary entry");
    call(&mut app, &ctx, "ui.edit.commit", json!({"move": "none"}));
    let a2 = app.session.active().and_then(|d| d.wb.sheet(0)).and_then(|sh| sh.cell(gridcraft_engine::core::CellRef::new(1, 0)).cloned());
    assert_eq!(a2.map(|c| (c.input_text(), c.py.is_some())), Some(("5".to_string(), false)));
}

#[cfg(not(target_arch = "wasm32"))]
mod agents_support {
    use super::*;
    use craft_control::agents::{AgentSettings, AgentSwitch, read_connection};

    /// AutoSave's batch waits for more changes or its delay: let the delay pass, so the next
    /// `logic` saves (or holds) the active workbook's changes.
    pub(super) fn make_autosave_batch_due(app: &mut SheetApp) {
        let d = app.session.active().unwrap();
        app.autosave_batches.insert(d.uid, crate::grid::AutosaveBatch { run: d.unsaved_run(), since: f64::MIN });
    }

    pub(super) fn temp(label: &str) -> std::path::PathBuf {
        #[allow(clippy::disallowed_methods)] // native-only fixture
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gridcraft-ui-agents-{label}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(super) fn agents(dir: &std::path::Path, launcher: bool, folder: &std::path::Path) -> crate::agents::Agents {
        let mut settings = AgentSettings::default();
        settings.read_root = folder.display().to_string();
        settings.write_root = folder.display().to_string();
        crate::agents::Agents::new(
            Some(dir.to_path_buf()),
            "GridCraft test".into(),
            AgentSwitch::fixed(true, launcher),
            settings,
            Box::new(|_| Ok(())),
        )
        .with_default_folder(None)
    }

    /// Runs `calls` from another thread over the window's agent connection while this thread runs
    /// the app's frames, as the app's loop would.
    pub(super) fn agent_calls(
        app: &mut SheetApp,
        ctx: &egui::Context,
        dir: &std::path::Path,
        calls: Vec<(&'static str, Json)>,
    ) -> Vec<Result<Json, String>> {
        let connection = read_connection(dir).unwrap().expect("the window publishes its connection while agents may use it");
        let token = std::fs::read_to_string(&connection.token_file).unwrap().trim().to_owned();
        let addr: std::net::SocketAddr = connection.addr().parse().unwrap();
        let client = std::thread::spawn(move || {
            let mut c = craft_automation::client::ControlClient::connect(addr, &token).unwrap();
            calls.into_iter().map(|(m, p)| c.call(m, p)).collect::<Vec<_>>()
        });
        while !client.is_finished() {
            poll_agents(app, ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        client.join().unwrap()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod agents {
    use super::agents_support::*;
    use super::*;
    use craft_control::agents::read_connection;

    #[test]
    fn agents_link_follows_the_switch() {
        let dir = temp("switch");
        let mut app = test_app();
        app.agents = Some(agents(&dir, false, &dir));
        let ctx = egui::Context::default();
        poll_agents(&mut app, &ctx);
        assert!(read_connection(&dir).unwrap().is_none(), "the switch is off: nothing may be published");
        assert!(app.agents.as_ref().unwrap().status().port.is_none());

        app.agents = Some(agents(&dir, true, &dir));
        poll_agents(&mut app, &ctx);
        let port = app.agents.as_ref().unwrap().status().port.expect("the switch is on: agents can connect");
        assert_eq!(read_connection(&dir).unwrap().map(|c| c.port), Some(port));
        app.agents = None;
        assert!(read_connection(&dir).unwrap().is_none(), "closing the link removes its connection file");
    }

    #[test]
    fn agent_requests_stay_in_the_agent_folders() {
        let dir = temp("folders");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("in.csv"), "inside,7\n").unwrap();
        std::fs::write(dir.join("private.csv"), "outside,91\n").unwrap();
        let mut app = test_app();
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        poll_agents(&mut app, &ctx);
        let outside = dir.join("private.csv").display().to_string();
        let replies = agent_calls(
            &mut app,
            &ctx,
            &dir,
            vec![
                ("app.open", json!({"path": outside})),
                ("app.open", json!({"path": folder.join("in.csv")})),
                ("ui.screenshot", json!({"path": dir.join("shot.png")})),
                ("engine.execute", json!({"command": "options.agents", "params": {"readRoot": dir}})),
                ("agent.folders", json!({})),
                ("ui.text", json!({"text": "x"})),
            ],
        );
        let refused = replies[0].as_ref().unwrap_err();
        assert!(refused.contains("outside the read root"), "{refused}");
        assert!(replies[1].is_ok(), "{:?}", replies[1]);
        assert!(replies[2].as_ref().unwrap_err().contains("outside the write root"), "{:?}", replies[2]);
        assert!(replies[3].as_ref().unwrap_err().contains("can't change"), "{:?}", replies[3]);
        assert_eq!(app.agents.as_ref().unwrap().settings().read_root, folder.display().to_string());
        let answered = replies[4].as_ref().unwrap();
        assert!(answered["write_folder"].as_str().is_some_and(|f| std::path::Path::new(f).ends_with("agents")), "{answered}");
        // The text it typed is applied in later passes: those run with the agent folders too.
        assert!(app.agent_input.is_some(), "queued agent input must keep the agent folders");
        // Once that input is gone, the frames are the person's again and nothing is kept for it.
        app.synthetic.clear();
        app.synthetic_pending = false;
        poll_agents(&mut app, &ctx);
        assert!(app.agent_input.is_none() && app.agent_seen.is_empty());
        // The person at the keyboard isn't confined: the same open runs from the window.
        assert!(app.run("file.open", json!({"path": outside})).is_ok());
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod agent_autosave {
    use super::agents_support::*;
    use super::*;

    #[test]
    fn autosave_keeps_an_agents_change_inside_the_agent_folders() {
        let dir = temp("autosave");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        // The person saved this workbook outside the agent folder and turned AutoSave on.
        let outside = dir.join("person.xlsx");
        app.run("cell.set", json!({"cell": "A1", "input": "mine"})).unwrap();
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        poll_agents(&mut app, &ctx);
        let replies =
            agent_calls(&mut app, &ctx, &dir, vec![("engine.execute", json!({"command": "cell.set", "params": {"cell": "A1", "input": "agent"}}))]);
        assert!(replies[0].is_ok(), "{:?}", replies[0]);
        // AutoSave's delay has passed.
        make_autosave_batch_due(&mut app);
        app.logic(&ctx);
        assert_eq!(std::fs::read(&outside).unwrap(), saved, "AutoSave wrote an agent's change outside the agent folders");
        assert!(app.ui.autosave, "the agent's change waits for the person's Save: AutoSave stays on");
        assert!(app.session.active().unwrap().is_dirty());
        // The person's own Save still writes it, and the workbook is theirs again.
        app.run("file.save", json!({})).unwrap();
        assert_ne!(std::fs::read(&outside).unwrap(), saved);
        app.logic(&ctx);
        assert!(app.agent_changed.is_empty());
    }

    /// Closing commits the open draft and saves at once: a draft an agent opened stays within the
    /// agent's folders then too, so the person is asked instead.
    #[test]
    fn closing_does_not_autosave_an_agents_draft_outside_its_folders() {
        let dir = temp("close-draft");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        poll_agents(&mut app, &ctx);
        let replies = agent_calls(&mut app, &ctx, &dir, vec![("ui.edit.begin", json!({"text": "by the agent"}))]);
        assert!(replies[0].is_ok(), "{replies:?}");
        app.run("file.close", json!({})).unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), saved, "closing wrote the agent's draft outside its folders");
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
    }

    /// Changes two agents made are saved together, so neither one's folders answer for the other's.
    #[test]
    fn a_later_agents_change_does_not_release_an_earlier_ones() {
        let dir = temp("two-grants");
        let (narrow, wide) = (dir.join("narrow"), dir.join("wide"));
        std::fs::create_dir_all(&narrow).unwrap();
        std::fs::create_dir_all(&wide).unwrap();
        let mut app = test_app();
        let path = wide.join("book.xlsx");
        app.run("file.saveAs", json!({"path": path})).unwrap();
        let saved = std::fs::read(&path).unwrap();
        app.ui.autosave = true;
        let ctx = egui::Context::default();
        for (folder, cell) in [(&narrow, "A1"), (&wide, "A2")] {
            app.agents = Some(agents(&dir, true, folder));
            poll_agents(&mut app, &ctx);
            let set = json!({"command": "cell.set", "params": {"cell": cell, "input": "agent"}});
            let replies = agent_calls(&mut app, &ctx, &dir, vec![("engine.execute", set)]);
            assert!(replies[0].is_ok(), "{replies:?}");
        }
        make_autosave_batch_due(&mut app);
        app.logic(&ctx);
        app.run("file.close", json!({})).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), saved, "the first agent may not write there");
        assert!(app.notice.is_some(), "the person is told that AutoSave waits for them");
    }

    /// An agent's change the person undoes and then redoes is still the agent's, also when the
    /// workbook was saved without it.
    #[test]
    fn a_redone_agents_change_stays_the_agents() {
        for save_between in [false, true] {
            let dir = temp(if save_between { "redo-saved" } else { "redo" });
            let folder = dir.join("agents");
            std::fs::create_dir_all(&folder).unwrap();
            let mut app = test_app();
            let outside = dir.join("person.xlsx");
            app.run("file.saveAs", json!({"path": outside})).unwrap();
            app.ui.autosave = true;
            app.agents = Some(agents(&dir, true, &folder));
            let ctx = egui::Context::default();
            poll_agents(&mut app, &ctx);
            let set = json!({"command": "cell.set", "params": {"cell": "A1", "input": "agent"}});
            assert!(agent_calls(&mut app, &ctx, &dir, vec![("engine.execute", set)])[0].is_ok());
            app.run("edit.undo", json!({})).unwrap();
            app.logic(&ctx);
            if save_between {
                app.run("file.save", json!({})).unwrap();
            }
            let saved = std::fs::read(&outside).unwrap();
            app.run("edit.redo", json!({})).unwrap();
            app.run("file.close", json!({})).unwrap();
            assert_eq!(std::fs::read(&outside).unwrap(), saved, "save_between: {save_between}");
        }
    }

    /// An agent's draft left open in a window that is no longer in front is still the agent's when
    /// the person comes back and commits it, whatever drafts other windows have, and only its own
    /// workbook is the agent's.
    #[test]
    fn an_agents_draft_in_another_window_stays_the_agents() {
        // What the other window shows meanwhile: nothing, the person's draft in the same cell of the
        // same workbook, or a draft the agent opened there too.
        for other_draft in ["none", "same cell", "agent"] {
            let dir = temp(&format!("parked-draft-{}", other_draft.replace(' ', "-")));
            let folder = dir.join("agents");
            std::fs::create_dir_all(&folder).unwrap();
            let mut app = test_app();
            let outside = dir.join("person.xlsx");
            app.run("file.saveAs", json!({"path": outside})).unwrap();
            let window = app.session.active_window().unwrap();
            app.run(if other_draft == "same cell" { "view.newWindow" } else { "file.new" }, json!({})).unwrap();
            let other = app.session.active_window().unwrap();
            let saved = std::fs::read(&outside).unwrap();
            app.ui.autosave = true;
            app.agents = Some(agents(&dir, true, &folder));
            let ctx = egui::Context::default();
            poll_agents(&mut app, &ctx);
            let begin = || vec![("ui.edit.begin", json!({"text": "agent"}))];
            // The agent's first draft is in the other window for "agent", so the one that counts is its second.
            if other_draft == "agent" {
                assert!(agent_calls(&mut app, &ctx, &dir, begin())[0].is_ok());
            }
            app.show_window(window);
            assert!(agent_calls(&mut app, &ctx, &dir, begin())[0].is_ok());
            app.show_window(other);
            if other_draft == "same cell" {
                app.begin_edit(Some("person".into()), false);
            } else if other_draft == "none" {
                // The person's own change to the other workbook stays theirs.
                app.run("cell.set", json!({"cell": "A1", "input": "person"})).unwrap();
            }
            poll_agents(&mut app, &ctx);
            app.show_window(window);
            assert!(app.editor.is_some(), "the draft is still open there");
            let uid = app.session.active().unwrap().uid;
            assert!(app.commit_edit(1, 0, false, false));
            app.run("window.close", json!({"window": window})).unwrap();
            crate::control::attribute_agent_changes(&mut app);
            assert!(app.agent_changed.contains_key(&uid), "{other_draft}");
            assert_eq!(app.agent_changed.len(), 1, "{other_draft}");
            assert_eq!(std::fs::read(&outside).unwrap(), saved, "{other_draft}");
        }
    }

    /// A draft two agents typed into is in neither one's folders; once the first agent's changes
    /// are saved, they no longer count against the second's.
    #[test]
    fn a_draft_of_two_agents_waits_and_saved_changes_do_not() {
        for saved_between in [false, true] {
            let dir = temp(if saved_between { "grants-saved" } else { "grants-draft" });
            let (first, second) = (dir.join("first"), dir.join("second"));
            std::fs::create_dir_all(&first).unwrap();
            std::fs::create_dir_all(&second).unwrap();
            let mut app = test_app();
            let path = if saved_between { &second } else { &first }.join("book.xlsx");
            app.run("file.saveAs", json!({"path": path})).unwrap();
            app.ui.autosave = true;
            let ctx = egui::Context::default();
            for folder in [&first, &second] {
                app.agents = Some(agents(&dir, true, folder));
                poll_agents(&mut app, &ctx);
                let text = folder.file_name().unwrap().to_str().unwrap().to_owned();
                let calls = if saved_between {
                    vec![("engine.execute", json!({"command": "cell.set", "params": {"cell": "A1", "input": text}}))]
                } else {
                    vec![("ui.edit.begin", json!({"text": text}))]
                };
                let replies = agent_calls(&mut app, &ctx, &dir, calls);
                assert!(replies[0].is_ok(), "{replies:?}");
                if saved_between && folder == &first {
                    app.run("file.save", json!({})).unwrap();
                }
            }
            let before = std::fs::read(&path).unwrap();
            app.run("file.close", json!({})).unwrap();
            assert_eq!(std::fs::read(&path).unwrap() != before, saved_between);
        }
    }

    /// An agent's draft is its own also when its text is the one the person was typing elsewhere.
    #[test]
    fn an_agents_draft_with_the_same_text_as_the_persons_is_still_the_agents() {
        let dir = temp("same-text");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        poll_agents(&mut app, &ctx);
        app.begin_edit(Some("same".into()), false);
        let saved = std::fs::read(&outside).unwrap();
        let select = json!({"command": "selection.set", "params": {"range": "D9"}});
        let replies = agent_calls(&mut app, &ctx, &dir, vec![("engine.execute", select), ("ui.edit.begin", json!({"text": "same"}))]);
        assert!(replies.iter().all(Result::is_ok), "{replies:?}");
        app.run("file.close", json!({})).unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), saved);
    }

    /// An agent's request to close saves only within that agent's own folders, also a workbook
    /// that another agent, whose folders hold the file, changed.
    #[test]
    fn an_agents_close_does_not_save_within_another_agents_folders() {
        use gridcraft_engine::file_access::{AutomationRoots, confine};
        let dir = temp("close-scope");
        let (one, other) = (dir.join("one"), dir.join("other"));
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let roots = |folder: &std::path::Path| AutomationRoots::new(Some(folder), Some(folder)).unwrap().unwrap();
        let (one_roots, other_roots) = (roots(&one), roots(&other));
        for (asking, saves) in [(&other_roots, false), (&one_roots, true)] {
            let mut app = test_app();
            let path = one.join("book.xlsx");
            app.run("file.saveAs", json!({"path": path})).unwrap();
            let saved = std::fs::read(&path).unwrap();
            app.ui.autosave = true;
            app.run("cell.set", json!({"cell": "A1", "input": "changed"})).unwrap();
            let d = app.session.active().unwrap();
            app.agent_changed.insert(d.uid, crate::AgentChange { roots: one_roots.clone(), saves: d.saves });
            confine(Some(asking), || app.run("file.close", json!({}))).unwrap();
            assert_eq!(std::fs::read(&path).unwrap() != saved, saves, "saves: {saves}");
            assert_eq!(app.session.documents().is_empty(), saves);
        }
    }

    /// A close or quit an agent asks for can wait on the macro editor's question about its draft.
    /// Once the person answers, it goes on within the folders of the agent that asked, and of one
    /// whose input gives the answer.
    #[test]
    fn a_close_that_waited_on_the_macro_editor_keeps_the_agents_folders() {
        use gridcraft_engine::file_access::{AutomationRoots, confine};
        let dir = temp("close-macro-draft");
        let (one, other) = (dir.join("one"), dir.join("other"));
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let roots = |folder: &std::path::Path| AutomationRoots::new(Some(folder), Some(folder)).unwrap().unwrap();
        let (holds_file, elsewhere) = (roots(&one), roots(&other));
        for quit in [false, true] {
            for (asking, answering, saves) in
                [(Some(&elsewhere), None, false), (Some(&holds_file), None, true), (Some(&holds_file), Some(&elsewhere), false), (None, None, true)]
            {
                let mut app = test_app();
                // Quitting goes on in the same pass when each workbook has its own native window.
                app.native_windows = quit;
                let path = one.join("book.xlsx");
                app.run("file.saveAs", json!({"path": path, "overwrite": true})).unwrap();
                let saved = std::fs::read(&path).unwrap();
                app.ui.autosave = true;
                app.run("cell.set", json!({"cell": "A1", "input": "the person's"})).unwrap();
                app.open_dialog("macroEditor", json!({"new": "Draft"}));
                let ed = app.macros.editor.as_mut().unwrap();
                ed.draft.steps.push(gridcraft_engine::model::Step::command("cell.set", json!({"cell": "A1", "input": "7"})));
                ed.dirty = true;
                let ctx = egui::Context::default();
                crate::framework::install_headless(&ctx);
                confine(asking, || if quit { app.request_quit(&ctx) } else { app.run("file.close", json!({})).map(|_| ()).unwrap() });
                assert!(app.macros.editor.is_some(), "the close waits for the editor");
                // Don't Save: the editor closes and leaves its draft.
                let ed = app.macros.editor.as_mut().unwrap();
                ed.dirty = false;
                ed.close_requested = true;
                let mut dialog = app.dialog.take().unwrap();
                let mut open = true;
                let mut out = confine(answering, || {
                    ctx.run_pass(egui::RawInput::default(), |ctx| crate::macro_editor::window(&mut app, ctx, &mut dialog, &mut open))
                });
                out.textures_delta.clear(); // not painted
                assert!(!open, "the editor closed");
                let case = format!("quit: {quit}, asking: {asking:?}, answering: {answering:?}");
                assert_eq!(std::fs::read(&path).unwrap() != saved, saves, "{case}");
                let asks = app.dialog.as_ref().is_some_and(|d| d.name() == "saveChanges");
                assert_eq!(asks, !saves, "the person is asked about what wasn't saved: {case}");
            }
        }
    }

    /// The person's answer about one workbook goes on with the quit an agent asked for, but doesn't
    /// let it save the next one outside that agent's folders. A quit of the person's own does.
    #[test]
    fn answering_one_workbook_keeps_an_agents_quit_within_its_folders() {
        use gridcraft_engine::file_access::{AutomationRoots, confine};
        let dir = temp("quit-scope");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let roots = AutomationRoots::new(Some(&folder), Some(&folder)).unwrap().unwrap();
        for (asking, saves) in [(Some(&roots), false), (None, true)] {
            let mut app = test_app();
            app.native_windows = true;
            app.run("cell.set", json!({"cell": "A1", "input": "never saved"})).unwrap();
            app.run("file.new", json!({})).unwrap();
            let path = dir.join("person.xlsx");
            app.run("file.saveAs", json!({"path": path, "overwrite": true})).unwrap();
            let saved = std::fs::read(&path).unwrap();
            app.run("cell.set", json!({"cell": "A1", "input": "the person's"})).unwrap();
            app.ui.autosave = true;
            // An earlier quit an agent asked for, which was cancelled, says nothing about this one.
            let ctx = egui::Context::default();
            confine(Some(&roots), || app.request_quit(&ctx));
            app.dialog = None;
            confine(asking, || app.request_quit(&ctx));
            assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "the workbook without a file is asked about");
            app.dialog = None;
            app.answer_save_changes(crate::SaveAnswer::DontSave, true, &ctx);
            assert_eq!(std::fs::read(&path).unwrap() != saved, saves, "asked by an agent: {}", asking.is_some());
            assert_eq!(app.dialog.is_some(), !saves, "the person is asked about what wasn't saved");
        }
    }

    /// A close an agent asked for that a running print job held is over: the person's own close
    /// afterwards saves.
    #[test]
    fn a_close_held_by_a_print_job_leaves_the_next_one_to_the_person() {
        use gridcraft_engine::file_access::{AutomationRoots, confine};
        let dir = temp("print-hold");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let roots = AutomationRoots::new(Some(&folder), Some(&folder)).unwrap().unwrap();
        let mut app = test_app();
        let path = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": path})).unwrap();
        let saved = std::fs::read(&path).unwrap();
        app.run("cell.set", json!({"cell": "A1", "input": "the person's"})).unwrap();
        app.ui.autosave = true;
        let (job, receiver) = std::sync::mpsc::channel();
        let receiver = std::cell::RefCell::new(Some(receiver));
        app.services.print_native = Some(Box::new(move |_, _| receiver.take().unwrap()));
        app.printing.printers.push(crate::printing::Printer::new("Queue"));
        app.run("ui.printSettings", json!({"printer": "Queue"})).unwrap();
        app.run("ui.printSubmit", json!({"sheets": "active"})).unwrap();
        let ctx = egui::Context::default();
        confine(Some(&roots), || app.run("ui.window.close", json!({}))).unwrap();
        app.flush_viewport_commands(&ctx);
        app.close_decision(&ctx);
        assert_eq!(std::fs::read(&path).unwrap(), saved, "the job holds the close");
        job.send(Ok("queued".into())).unwrap();
        app.poll_printing(&ctx);
        assert!(!app.printing.busy());
        app.close_decision(&ctx);
        assert!(std::fs::read(&path).unwrap() != saved, "the person's close saves");
        assert!(app.dialog.is_none());
    }

    /// A workbook that input still waits for isn't saved and closed unasked: the rest of the input
    /// would go to another workbook, or nowhere once the app has quit.
    #[test]
    fn a_close_asks_while_queued_input_waits() {
        for (batches, applying, closes) in [(0, false, true), (1, false, false), (1, true, true), (2, true, false)] {
            let dir = temp("close-queued");
            let mut app = test_app();
            app.run("file.saveAs", json!({"path": dir.join("book.xlsx")})).unwrap();
            app.run("cell.set", json!({"cell": "A1", "input": "x"})).unwrap();
            app.ui.autosave = true;
            app.synthetic.extend(std::iter::repeat_n(vec![egui::Event::Text("y".into())], batches));
            app.applying_synthetic = applying;
            app.run("file.close", json!({})).unwrap();
            assert_eq!(app.session.documents().is_empty(), closes, "{batches} queued, applying one: {applying}");
            assert_eq!(app.dialog.is_none(), closes);
        }
    }

    /// Input of two agents waits together: what the first one's changes is not saved within the
    /// second one's folders, which hold the file.
    #[test]
    fn input_queued_by_two_agents_is_not_saved_within_the_second_ones_folders() {
        let dir = temp("input-of-two");
        let (first, second) = (dir.join("first"), dir.join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let mut app = test_app();
        let path = second.join("book.xlsx");
        app.run("file.saveAs", json!({"path": path})).unwrap();
        let saved = std::fs::read(&path).unwrap();
        app.ui.autosave = true;
        let ctx = egui::Context::default();
        for (folder, call) in [(&first, ("ui.text", json!({"text": "x"}))), (&second, ("ui.move", json!({"x": 900.0, "y": 700.0})))] {
            app.agents = Some(agents(&dir, true, folder));
            poll_agents(&mut app, &ctx);
            let replies = agent_calls(&mut app, &ctx, &dir, vec![call]);
            assert!(replies[0].is_ok(), "{replies:?}");
        }
        // A later pass applies the first agent's input: here, the edit it makes.
        app.with_agent_input(|app| app.run("cell.set", json!({"cell": "B2", "input": "typed by the first"}))).unwrap();
        app.synthetic.clear();
        app.synthetic_pending = false;
        poll_agents(&mut app, &ctx);
        assert!(app.agent_input.is_none());
        app.run("file.close", json!({})).unwrap();
        assert!(std::fs::read(&path).unwrap() == saved, "saved the first agent's change within the second one's folders");
        assert!(!app.session.documents().is_empty(), "the person is asked");
    }

    /// The person's own change falls due while an agent's queued input confines the pass to the
    /// agent's folders: AutoSave waits for a pass without that input, rather than failing and
    /// turning itself off, and saves it then.
    #[test]
    fn autosave_waits_for_a_pass_without_an_agents_queued_input() {
        let dir = temp("input-scope");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.run("cell.set", json!({"cell": "A1", "input": "mine"})).unwrap();
        app.agents = Some(agents(&dir, true, &folder));
        // The agent's input is queued after the person's change, which stays theirs.
        app.agent_seen = workbooks(&app);
        app.agent_input = gridcraft_engine::file_access::AutomationRoots::new(Some(&folder), Some(&folder)).unwrap();
        let ctx = egui::Context::default();
        make_autosave_batch_due(&mut app);
        app.synthetic_pending = true;
        app.with_agent_input(|app| app.logic(&ctx));
        assert_eq!(std::fs::read(&outside).unwrap(), saved, "nothing is written while the agent's folders are in force");
        assert!(app.ui.autosave && app.message.is_none(), "the save waits: AutoSave stays on and says nothing");
        // The queue empties: `poll_agents` lets the input go during the pass, which still runs
        // confined to the agent's folders, so the save still waits.
        app.synthetic.clear();
        app.synthetic_pending = false;
        let roots = app.agent_input.clone();
        app.with_agent_input(|app| app.logic(&ctx));
        assert!(app.agent_input.is_none(), "the pass let the agent's input go");
        // The hold ends with the pass: AutoSave asks to check again soon, also in an idle app.
        let recheck = gridcraft_engine::file_access::confine(roots.as_ref(), || app.autosave_active_batch());
        assert!(recheck, "a hold by the pass's confinement is checked again soon");
        assert_eq!(std::fs::read(&outside).unwrap(), saved, "the pass that empties the queue is still confined");
        assert!(app.ui.autosave && app.message.is_none(), "and AutoSave stays on");
        app.with_agent_input(|app| app.logic(&ctx));
        assert_ne!(std::fs::read(&outside).unwrap(), saved, "a pass without the agent's input saves the person's change");
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod agent_writes {
    use super::agents_support::*;
    use super::*;
    use gridcraft_engine::file_access::AutomationRoots;

    #[test]
    fn an_agents_screenshot_is_written_through_its_folder_not_by_path() {
        let dir = temp("shot-write");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let roots = AutomationRoots::new(Some(&folder), Some(&folder)).unwrap().unwrap();
        let image = || std::sync::Arc::new(egui::ColorImage::filled([4, 3], egui::Color32::RED));
        // Checked again as it is written: a path outside the folder writes nothing, even though
        // nothing checked it before.
        let outside = dir.join("outside.png");
        let refused = save_image(image(), outside.to_str(), Some(&roots));
        assert_eq!(refused["ok"], json!(false), "{refused}");
        assert!(!outside.exists());
        let inside = folder.join("shot.png");
        let written = save_image(image(), inside.to_str(), Some(&roots));
        assert_eq!(written["ok"], json!(true), "{written}");
        assert!(std::fs::read(&inside).unwrap().starts_with(b"\x89PNG"));
    }

    /// An agent's typed input is applied by later passes; what it changes is the agent's for
    /// AutoSave, while the input is still queued and after the queue has emptied.
    #[test]
    fn autosave_keeps_changes_made_by_an_agents_queued_input_inside_its_folders() {
        for pending in [true, false] {
            let dir = temp(if pending { "input-pending" } else { "input-done" });
            let folder = dir.join("agents");
            std::fs::create_dir_all(&folder).unwrap();
            let mut app = test_app();
            let outside = dir.join("person.xlsx");
            app.run("file.saveAs", json!({"path": outside})).unwrap();
            let saved = std::fs::read(&outside).unwrap();
            app.ui.autosave = true;
            app.agents = Some(agents(&dir, true, &folder));
            let ctx = egui::Context::default();
            poll_agents(&mut app, &ctx);
            agent_calls(&mut app, &ctx, &dir, vec![("ui.text", json!({"text": "x"}))]);
            assert!(app.agent_input.is_some());
            // A later pass applies the agent's input: here, the edit it makes.
            app.run("cell.set", json!({"cell": "B2", "input": "typed by the agent"})).unwrap();
            if !pending {
                app.synthetic.clear();
                app.synthetic_pending = false;
            }
            make_autosave_batch_due(&mut app);
            app.logic(&ctx);
            assert_eq!(std::fs::read(&outside).unwrap(), saved, "pending={pending}: AutoSave wrote the agent's input outside its folders");
            assert!(app.ui.autosave, "pending={pending}: the agent's change waits, AutoSave stays on");
            assert!(app.session.active().unwrap().is_dirty(), "pending={pending}");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod launch_control {
    use super::agents_support::*;
    use super::*;
    use craft_control::agents::{AgentFolders, AgentSwitch};

    /// `--control` runs the framework's server for the whole run, and its requests stay in the
    /// folders the launch named, as an agent's do.
    #[test]
    fn control_requests_are_confined_like_an_agents() {
        let dir = temp("launch");
        let folder = dir.join("roots");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("in.csv"), "inside,7\n").unwrap();
        std::fs::write(dir.join("private.csv"), "outside,91\n").unwrap();
        let token = "ab".repeat(32);
        let host = craft_ui::runtime::windows::WindowHost::of(&egui::Context::default());
        let (requests, server) = craft_automation::server::listen(0, token.clone(), host).unwrap();
        let addr = server.addr;
        let mut folders = AgentFolders::default();
        folders.read = Some(folder.clone());
        folders.write = Some(folder.clone());
        let mut app = test_app();
        // The switch is off: `--control` doesn't depend on it.
        let agents =
            crate::agents::Agents::new(None, "GridCraft test".into(), AgentSwitch::fixed(true, false), Default::default(), Box::new(|_| Ok(())))
                .with_default_folder(None)
                .launched_with_control(server, requests, Some(folders));
        assert!(agents.status().launch_flags);
        app.agents = Some(agents);
        let ctx = egui::Context::default();
        let outside = dir.join("private.csv");
        let inside = folder.join("in.csv");
        let client = std::thread::spawn(move || {
            let mut c = craft_automation::client::ControlClient::connect(addr, &token).unwrap();
            vec![c.call("app.open", json!({"path": outside})), c.call("app.open", json!({"path": inside}))]
        });
        while !client.is_finished() {
            poll_agents(&mut app, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let replies = client.join().unwrap();
        assert!(replies[0].as_ref().unwrap_err().contains("outside the read root"), "{:?}", replies[0]);
        assert!(replies[1].is_ok(), "{:?}", replies[1]);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod agent_input_frames {
    use super::agents_support::*;
    use super::*;

    /// One desktop frame: the agent's queued input goes into the raw input, then `logic` and `ui`
    /// run as the desktop app runs them (`SheetApp::with_agent_input`).
    fn frame(app: &mut SheetApp, ctx: &egui::Context) {
        let mut raw = raw_of(egui::vec2(1200.0, 800.0));
        app.raw_input_hook(ctx, &mut raw);
        app.with_agent_input(|app| app.logic(ctx));
        let _ = ui_pass(ctx, raw, |ui| app.with_agent_input(|app| app.ui(ui)));
    }

    /// Text an agent types into the grid is applied by later UI passes. AutoSave doesn't write
    /// that change outside the agent folders: not while the input is still being applied, and not
    /// after the queue has emptied.
    #[test]
    fn autosave_keeps_an_agents_typed_input_inside_its_folders() {
        let dir = temp("typed");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        for _ in 0..3 {
            frame(&mut app, &ctx);
        }
        let replies = agent_calls(
            &mut app,
            &ctx,
            &dir,
            vec![
                ("engine.execute", json!({"command": "selection.set", "params": {"range": "C3"}})),
                ("ui.text", json!({"text": "typed by the agent"})),
                ("ui.key", json!({"key": "Enter"})),
            ],
        );
        assert!(replies.iter().all(Result::is_ok), "{replies:?}");
        let mut applied = false;
        for _ in 0..40 {
            make_autosave_batch_due(&mut app);
            frame(&mut app, &ctx);
            assert_eq!(std::fs::read(&outside).unwrap(), saved, "AutoSave wrote the agent's typed input outside its folders");
            applied |= app.run("cell.get", json!({"cell": "C3"})).is_ok_and(|c| c["input"] == json!("typed by the agent"));
            if applied && app.synthetic.is_empty() && !app.synthetic_pending && app.agent_input.is_none() {
                break;
            }
        }
        assert!(applied, "the typed input must reach the cell through the UI passes");
        assert!(app.agent_input.is_none(), "the queue emptied and the frames are the person's again");
        // After the queue emptied, AutoSave still keeps the agent's change inside its folders.
        for _ in 0..3 {
            make_autosave_batch_due(&mut app);
            frame(&mut app, &ctx);
        }
        assert_eq!(std::fs::read(&outside).unwrap(), saved);
        assert!(app.session.active().unwrap().is_dirty());
        assert!(app.ui.autosave, "the agent's change waits for the person's Save: AutoSave stays on");
    }

    /// The agent types into a cell and stops before Enter; the person commits the draft later.
    /// The committed change is still the agent's: AutoSave keeps it inside the agent folders.
    #[test]
    fn a_draft_the_agent_left_open_stays_the_agents_when_the_person_commits_it() {
        let dir = temp("draft");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        for _ in 0..3 {
            frame(&mut app, &ctx);
        }
        let replies = agent_calls(
            &mut app,
            &ctx,
            &dir,
            vec![("engine.execute", json!({"command": "selection.set", "params": {"range": "D4"}})), ("ui.text", json!({"text": "left open"}))],
        );
        assert!(replies.iter().all(Result::is_ok), "{replies:?}");
        for _ in 0..40 {
            frame(&mut app, &ctx);
            if app.synthetic.is_empty() && !app.synthetic_pending && app.agent_input.is_none() {
                break;
            }
        }
        assert!(app.editor.is_some(), "the agent's draft is still open");
        assert!(app.agent_input.is_none(), "its input is all applied");
        // The person commits the draft (Enter in their own frame).
        assert!(app.commit_edit(1, 0, false, false));
        for _ in 0..3 {
            make_autosave_batch_due(&mut app);
            frame(&mut app, &ctx);
        }
        assert!(app.run("cell.get", json!({"cell": "D4"})).is_ok_and(|c| c["input"] == json!("left open")));
        assert_eq!(std::fs::read(&outside).unwrap(), saved, "AutoSave wrote the agent's draft outside its folders");
        assert!(app.ui.autosave, "the agent's change waits for the person's Save: AutoSave stays on");
    }

    /// A draft an agent opens directly (`ui.edit.begin` with text, no queued keys) and the person
    /// commits later is still the agent's edit for AutoSave.
    #[test]
    fn a_draft_the_agent_opened_directly_stays_the_agents_when_the_person_commits_it() {
        let dir = temp("direct-draft");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        for _ in 0..3 {
            frame(&mut app, &ctx);
        }
        let replies = agent_calls(
            &mut app,
            &ctx,
            &dir,
            vec![
                ("engine.execute", json!({"command": "selection.set", "params": {"range": "D5"}})),
                ("ui.edit.begin", json!({"text": "opened directly"})),
            ],
        );
        assert!(replies.iter().all(Result::is_ok), "{replies:?}");
        assert!(app.editor.is_some() && app.agent_input.is_none(), "a direct draft, no queued input");
        assert!(app.commit_edit(1, 0, false, false));
        for _ in 0..3 {
            make_autosave_batch_due(&mut app);
            frame(&mut app, &ctx);
        }
        assert!(app.run("cell.get", json!({"cell": "D5"})).is_ok_and(|c| c["input"] == json!("opened directly")));
        assert_eq!(std::fs::read(&outside).unwrap(), saved, "AutoSave wrote the agent's direct draft outside its folders");
        assert!(app.ui.autosave, "the agent's change waits for the person's Save: AutoSave stays on");
    }

    /// The person's own draft is saved by AutoSave as before, also when an agent request that
    /// didn't change it ran meanwhile.
    #[test]
    fn the_persons_own_draft_is_still_autosaved() {
        let dir = temp("own-draft");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        frame(&mut app, &ctx);
        app.begin_edit(Some("mine".into()), false);
        // An agent request that is refused, or only reads, leaves the person's draft theirs.
        let replies = agent_calls(&mut app, &ctx, &dir, vec![("ui.edit.unknown", json!({})), ("engine.commands", json!({}))]);
        assert!(replies[0].is_err(), "{replies:?}");
        assert!(app.commit_edit(1, 0, false, false));
        make_autosave_batch_due(&mut app);
        frame(&mut app, &ctx);
        assert_ne!(std::fs::read(&outside).unwrap(), saved, "the person's own edit must still be autosaved");
    }

    /// A pointer move an agent queues over the person's open draft leaves the draft theirs: AutoSave
    /// still saves their commit.
    #[test]
    fn queued_input_that_leaves_the_persons_draft_alone_keeps_it_theirs() {
        let dir = temp("move-draft");
        let folder = dir.join("agents");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = test_app();
        let outside = dir.join("person.xlsx");
        app.run("file.saveAs", json!({"path": outside})).unwrap();
        let saved = std::fs::read(&outside).unwrap();
        app.ui.autosave = true;
        app.agents = Some(agents(&dir, true, &folder));
        let ctx = egui::Context::default();
        frame(&mut app, &ctx);
        app.begin_edit(Some("mine".into()), false);
        let replies = agent_calls(&mut app, &ctx, &dir, vec![("ui.move", json!({"x": 900.0, "y": 700.0}))]);
        assert!(replies[0].is_ok(), "{replies:?}");
        for _ in 0..40 {
            frame(&mut app, &ctx);
            if app.synthetic.is_empty() && !app.synthetic_pending && app.agent_input.is_none() {
                break;
            }
        }
        assert!(app.editor.is_some(), "the person's draft is still open");
        assert!(app.commit_edit(1, 0, false, false));
        make_autosave_batch_due(&mut app);
        frame(&mut app, &ctx);
        assert_ne!(std::fs::read(&outside).unwrap(), saved, "the person's own commit must still be autosaved");
    }
}
