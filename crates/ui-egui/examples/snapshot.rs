//! Renders the whole GridCraft window offscreen (wgpu, no window) to a PNG.
//!
//! `cargo run --release -p gridcraft-ui-egui --example snapshot -- [--sample sales] [--in file.xlsx]
//!  [--size 1440x900] [--scale 2] [--cmd 'id={json}']... [--tab Insert] [--dark] [--language en|es|zh|ja|ko|ru|pt|de|cs|fr|tr|hi|bn|mr|te|ta|gu|kn|ml|or|pa]
//!  [--pane name] [--object id] [--dialog 'name={json}'] [--quick-analysis formatting|charts|totals|tables|sparklines] [--refedit key=A1:B2] [--hf-edit header|footer]
//!  [--web address|given|navigator|getdata|menu|pane|properties|notice] out.png`
//!
//! `--refedit key=range` collapses the open dialog to its reference box `key`, then selects
//! `range` on the grid, as a person picking a range for that box does.
//!
//! `--web scene` shows Data › From Web with made-up data and a fetcher that never touches the
//! network: `address` is its first step, `given` that step with an address an agent put there,
//! `navigator` the second step after a look-up, `getdata` and `menu` are the Get Data and Refresh
//! All menus over a connection's table, `pane` is Queries & Connections for a workbook from a file
//! with one of its two sites allowed, `properties` one of its connections' properties, and
//! `notice` is that workbook as it opens.

use gridcraft_engine::web::WebResponse;
use gridcraft_engine::{DocState, Session, Trust};
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;

/// The made-up page and feeds of the `--web` scenes, by address.
fn canned(url: &str) -> Result<WebResponse, String> {
    let answer = |kind: &str, body: String| Ok(WebResponse { content_type: kind.into(), body: body.into_bytes() });
    if url.contains("/rates") {
        let rows: String = (2..=13)
            .map(|day| format!("<tr><td>2026-01-{day:02}</td><td>10.{}</td><td>9.{}</td><td>12.{}</td></tr>", 80 + day, 20 + day, 40 + day))
            .collect();
        let cities = "<tr><td>Lund</td><td>95,000</td></tr><tr><td>Ystad</td><td>30,000</td></tr><tr><td>Kalmar</td><td>42,000</td></tr>";
        answer(
            "text/html",
            format!(
                "<html><body><table id=\"rates\"><tr><th>Date</th><th>EUR</th><th>USD</th><th>GBP</th></tr>{rows}</table>\
                 <table id=\"cities\"><tr><th>City</th><th>People</th></tr>{cities}</table>\
                 <table><tr><th>Office</th><th>Opens</th><th>Closes</th></tr><tr><td>Lund</td><td>08:00</td><td>17:00</td></tr></table></body></html>"
            ),
        )
    } else if url.contains("/prices") {
        answer("text/csv", "item,price\nPaper,49\nPens,19\nBinders,35\n".into())
    } else if url.contains("/weather") {
        answer("text/csv", "city,high,low\nLund,4,-1\nYstad,5,0\n".into())
    } else {
        Err("the site answered 404".into())
    }
}

/// A workbook with web connections, saved and opened again as a file from anyone: none of its
/// sites is allowed yet. `by_itself` makes the first one refresh when the workbook opens.
fn web_workbook(by_itself: bool) -> Session {
    let mut made = Session::new();
    made.new_workbook();
    made.web.host = true;
    for (url, name, table, on_open) in
        [("https://example.com/rates", "Rates", Some("rates"), by_itself), ("https://data.example.org/prices.csv", "Prices", None, false)]
    {
        made.execute("data.fromWeb", json!({"url": url, "name": name, "sheet": name, "table": table, "refreshOnOpen": on_open})).expect("import");
        for job in made.take_web_jobs() {
            made.deliver_web(job.id, canned(&job.url));
        }
    }
    let bytes = gridcraft_xlsx::write_xlsx(&made.active().expect("workbook").wb).expect("write");
    let (book, _) = gridcraft_xlsx::read_xlsx(&bytes).expect("read");
    let mut session = Session::new();
    session.add_document(DocState::new(book, None, "Rates".into(), Trust::FromFile));
    session
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut sample = None;
    let mut input = None;
    let mut size = (1440.0f32, 900.0f32);
    let mut scale = 2.0f32;
    let mut cmds: Vec<String> = vec![];
    let mut tab = None;
    let mut dark = false;
    let mut pane: Option<String> = None;
    let mut chart: Option<u32> = None;
    let mut dialog: Option<String> = None;
    let mut language: Option<String> = None;
    let mut hf_edit: Option<String> = None;
    let mut quick: Option<String> = None;
    let mut refedit: Option<String> = None;
    let mut web: Option<String> = None;
    let mut out = "snapshot.png".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--sample" => {
                i += 1;
                sample = args.get(i).cloned();
            }
            "--in" => {
                i += 1;
                input = args.get(i).cloned();
            }
            "--size" => {
                i += 1;
                if let Some((w, h)) = args.get(i).and_then(|s| s.split_once('x')) {
                    size = (w.parse().unwrap_or(1440.0), h.parse().unwrap_or(900.0));
                }
            }
            "--scale" => {
                i += 1;
                scale = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(2.0);
            }
            "--cmd" => {
                i += 1;
                if let Some(c) = args.get(i) {
                    cmds.push(c.clone());
                }
            }
            "--tab" => {
                i += 1;
                tab = args.get(i).cloned();
            }
            "--dark" => dark = true,
            "--pane" => {
                i += 1;
                pane = args.get(i).cloned();
            }
            // Selects a floating object of any kind by id (`--chart` is the older spelling).
            "--object" | "--chart" => {
                i += 1;
                chart = args.get(i).and_then(|s| s.parse().ok());
            }
            "--dialog" => {
                i += 1;
                dialog = args.get(i).cloned();
            }
            "--quick-analysis" => {
                i += 1;
                quick = args.get(i).cloned();
            }
            "--refedit" => {
                i += 1;
                refedit = args.get(i).cloned();
            }
            "--hf-edit" => {
                i += 1;
                hf_edit = args.get(i).cloned();
            }
            "--web" => {
                i += 1;
                web = args.get(i).cloned();
            }
            "--language" => {
                i += 1;
                language = args.get(i).cloned();
            }
            other => out = other.to_string(),
        }
        i += 1;
    }
    // Catalog the installed fonts first (the app scans in the background from its first frame), so
    // the workbook's fonts are drawn in their own faces, not a substitute.
    let _ = gridcraft_ui_egui::fonts::catalog();
    let mut session = Session::new();
    if let Some(scene) = web.as_deref().filter(|scene| !matches!(*scene, "address" | "given" | "navigator")) {
        session = web_workbook(scene == "notice");
    } else if let Some(p) = &input {
        session.execute("file.open", json!({"path": p})).expect("open");
    } else if let Some(s) = &sample {
        session.execute("file.new", json!({"sample": s})).expect("sample");
    } else {
        session.new_workbook();
    }
    for c in &cmds {
        let (id, p) = c.split_once('=').map(|(a, b)| (a.to_string(), serde_json::from_str(b).unwrap_or(json!({})))).unwrap_or((c.clone(), json!({})));
        if let Err(e) = session.execute(&id, p) {
            eprintln!("{id}: {e}");
        }
    }
    let ctx = egui::Context::default();
    gridcraft_ui_egui::framework::install_headless(&ctx);
    let mut harness = egui_kittest::Harness::builder()
        .with_context(ctx.clone())
        .with_size(egui::vec2(size.0, size.1))
        .with_pixels_per_point(scale)
        .with_max_steps(12)
        .wgpu()
        .build_ui_state(
            move |ui, app: &mut SheetApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            {
                let services =
                    if web.is_some() { Services { fetch_web: Some(std::sync::Arc::new(canned)), ..Default::default() } } else { Default::default() };
                let mut app = SheetApp::new(session, services);
                app.ui.dark = dark;
                if let Some(code) = &language
                    && let Some(l) = gridcraft_ui_egui::i18n::Language::parse(code)
                {
                    app.ui.language = l;
                }
                if matches!(web.as_deref(), Some("getdata" | "menu")) {
                    app.ui.ribbon_tab = "Data".into();
                }
                if let Some(t) = tab {
                    app.ui.ribbon_tab = t;
                }
                app.grid.pane = pane;
                app.select_object_id(chart);
                if let Some(d) = &dialog {
                    let (name, p) =
                        d.split_once('=').map(|(a, b)| (a, serde_json::from_str(b).unwrap_or(json!({})))).unwrap_or((d.as_str(), json!({})));
                    app.open_dialog(name, p);
                }
                if let Some(name) = &quick {
                    use gridcraft_ui_egui::quick_analysis::Tab;
                    app.grid.quick_analysis.tab = match name.as_str() {
                        "charts" => Tab::Charts,
                        "totals" => Tab::Totals,
                        "tables" => Tab::Tables,
                        "sparklines" => Tab::Sparklines,
                        _ => Tab::Formatting,
                    };
                    if let Err(e) = gridcraft_ui_egui::quick_analysis::toggle(&mut app, Some(true)) {
                        eprintln!("quick analysis: {e}");
                    }
                }
                // Page Layout view: edit the first page's centre header (or footer) section.
                let active = app.session.active().and_then(|d| d.wb.active().cloned().map(|s| (d.wb.active_sheet(), s)));
                if let (Some(part), Some((si, sh))) = (&hf_edit, active) {
                    let zone = gridcraft_engine::paper::HfZone { footer: part == "footer", section: 1 };
                    gridcraft_ui_egui::paper_view::begin(&mut app, si, &sh, (0, 0), zone);
                }
                app.before_input(&ctx);
                app
            },
        );
    if web.is_some() {
        // A frame first: in it the app tells the engine that it has a fetcher.
        harness.state_mut().before_input(&ctx);
        harness.step();
    }
    let address = "https://example.com/rates";
    match web.as_deref() {
        // The first step, with an address typed.
        Some("address") => harness.state_mut().open_dialog("fromWeb", json!({"url": address})),
        // The first step as an agent opens it, with an address the person didn't type.
        Some("given") => {
            let roots = gridcraft_engine::file_access::AutomationRoots::none();
            gridcraft_engine::file_access::confine(Some(&roots), || {
                gridcraft_ui_egui::control::handle(harness.state_mut(), &ctx, "ui.dialog", &json!({"name": "fromWeb", "url": address}));
            });
        }
        // The second step: the first one hands over once its address was looked up.
        Some("navigator") => {
            let app = harness.state_mut();
            app.open_dialog("fromWeb", json!({"url": address}));
            app.run("data.webPreview", json!({"url": address})).expect("look up");
            if let Some(d) = app.dialog.as_mut() {
                d.values.insert("lookedUp".into(), json!(address));
            }
        }
        // The Get Data menu or the Refresh All menu, with the active cell in the table a
        // connection fills.
        Some(scene @ ("getdata" | "menu")) => {
            use egui_kittest::kittest::Queryable as _;
            harness.state_mut().run("sheet.activate", json!({"sheet": "Rates"})).expect("show the sheet");
            harness.state_mut().before_input(&ctx);
            harness.step();
            let button = if scene == "menu" { "Refresh\nAll" } else { "Get Data\n(Text/CSV)" };
            let button = harness.state().ui.language.tr(button).replace('\n', " ");
            harness.get_by_label(&format!("{button} options")).click();
        }
        // One site of the file's two was allowed and its connection refreshed; the other waits.
        Some("pane") => {
            let app = harness.state_mut();
            app.run("sheet.activate", json!({"sheet": "Prices"})).expect("show the sheet");
            app.session.run("data.allowConnections", json!({"sites": ["https://data.example.org"]})).expect("allow");
            app.run("data.refreshConnection", json!({"name": "Prices"})).expect("refresh");
            app.run_or_alert("data.queriesConnections", json!({}));
        }
        // Over the sheet the connection fills.
        Some("properties") => {
            let app = harness.state_mut();
            app.run("sheet.activate", json!({"sheet": "Rates"})).expect("show the sheet");
            app.open_dialog("connectionProperties", json!({"name": "Rates"}));
        }
        _ => {}
    }
    // The workbook's installed fonts bind once the font scan is done; frames past the first few
    // apply them, so the snapshot shows them as the app does.
    // Keep the Craft runtime on the same theme and scale as the production host.
    for _ in 0..14 {
        harness.state_mut().before_input(&ctx);
        harness.step();
        if web.is_some() {
            // The fetcher answers on its own thread: the next frame writes what it brought.
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    if web.is_some() {
        // The toast of the import is not what the scene is about.
        harness.state_mut().toast = None;
        harness.state_mut().before_input(&ctx);
        harness.step();
    }
    if let Some((key, range)) = refedit.as_deref().and_then(|r| r.split_once('=')) {
        let app = harness.state_mut();
        if let Some(mut d) = app.dialog.take() {
            d.collapse_to(app, key);
            app.dialog = Some(d);
        }
        app.session.execute("selection.set", json!({"range": range})).expect("select");
        for _ in 0..8 {
            harness.state_mut().before_input(&ctx);
            harness.step();
        }
    }
    let img = harness.render().expect("render");
    img.save(&out).expect("save png");
    eprintln!("wrote {out} ({}x{})", img.width(), img.height());
}
