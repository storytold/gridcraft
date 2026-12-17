//! Plain `mcp` and the open window: the switch, the closed-app choice, the token handshake and the
//! agent folders, against the framework's own control server.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use craft_automation::agents::{Connection, TOKEN_FILE, write_connection};
use craft_automation::control::ControlRequest;
use craft_automation::server::Listening;
use craft_control::agents::WhenAppClosed;
use serde_json::{Value, json};

use crate::Backend;
use crate::agents::{FOLDERS_METHOD, LiveBackend, LiveConfig, Window, kept_to_folders, read_agents_file, write_settings};
use gridcraft_engine::file_access::AutomationRoots;

fn temp(label: &str) -> PathBuf {
    #[allow(clippy::disallowed_methods)] // native-only fixture
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("gridcraft-agents-{label}-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path, allowed: fn(bool) -> bool, when_closed: WhenAppClosed) -> LiveConfig {
    let mut cfg = LiveConfig::new(dir.to_path_buf());
    cfg.allowed = allowed;
    cfg.when_closed = Some(when_closed);
    cfg.default_folder = None;
    cfg
}

fn yes(_: bool) -> bool {
    true
}

fn no(_: bool) -> bool {
    false
}

/// A window: the framework's control server with the token in `dir`, published in `dir` as an
/// app publishes it. The returned receiver gets the requests the "app" runs.
fn window(dir: &Path) -> (Listening, Receiver<ControlRequest>) {
    let token_file = dir.join(TOKEN_FILE);
    let token = craft_automation::security::server_token(None, Some(&token_file)).unwrap();
    let host = craft_ui::runtime::windows::WindowHost::of(&egui::Context::default());
    let (requests, server) = craft_automation::server::listen(0, token, host).unwrap();
    write_connection(dir, &Connection::new(server.addr.port(), token_file, "GridCraft test")).unwrap();
    (server, requests)
}

/// Answers requests on another thread: `ping` with the method name, so a reply shows it came
/// from the window.
fn serve(requests: Receiver<ControlRequest>) {
    std::thread::spawn(move || {
        while let Ok(req) = requests.recv() {
            let _ = req.reply.send(json!({"ok": true, "result": format!("window {}", req.method)}));
        }
    });
}

/// As [`serve`], but `agent.folders` gets `folders`, as an app keeping agents to folders answers.
fn serve_with_folders(requests: Receiver<ControlRequest>, folders: Value) {
    std::thread::spawn(move || {
        while let Ok(req) = requests.recv() {
            let result = if req.method == FOLDERS_METHOD { folders.clone() } else { json!(format!("window {}", req.method)) };
            let _ = req.reply.send(json!({"ok": true, "result": result}));
        }
    });
}

/// The window in `dir`, signed in with its token, as `mcp --connect` reaches it.
fn signed_in(dir: &Path, server: &Listening) -> Window {
    let token = std::fs::read_to_string(dir.join(TOKEN_FILE)).unwrap().trim().to_owned();
    let mut window = Window::new(server.addr.port(), token);
    window.connect().unwrap();
    window
}

/// `mcp --connect` works only in an app that keeps agents to its agent folders; one that keeps
/// them to none, or doesn't say which (an older app), is refused before any tool call.
#[test]
fn connect_runs_inside_the_apps_folders_or_refuses() {
    let dir = temp("connect");
    let (server, requests) = window(&dir);
    serve_with_folders(requests, craft_control::agents::folders_answer(&craft_control::agents::AgentFolders::default()));
    let mut kept = kept_to_folders(signed_in(&dir, &server)).unwrap();
    assert_eq!(kept.call("ping", json!({})).unwrap(), json!("window ping"));

    let unrestricted = crate::agents::folders_answer(None);
    for (label, answer) in [("unrestricted", Some(unrestricted)), ("silent", None)] {
        let dir = temp(label);
        let (server, requests) = window(&dir);
        match answer {
            Some(answer) => serve_with_folders(requests, answer),
            None => serve(requests),
        }
        let err = kept_to_folders(signed_in(&dir, &server)).err().unwrap();
        assert!(err.contains("--automation-read-root"), "{label}: {err}");
    }
}

/// With the command's roots, plain `mcp` uses the open window only while the window's agent
/// folders lie inside them; otherwise it works without a window, inside the roots.
#[test]
fn the_window_is_used_only_while_its_folders_lie_inside_the_roots() {
    let dir = temp("inside");
    let roots_dir = dir.join("roots");
    let inside = roots_dir.join("agents");
    let outside = dir.join("elsewhere");
    for d in [&inside, &outside] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (_server, requests) = window(&dir);
    serve(requests);
    let with_roots = |dir: &Path| {
        let mut cfg = config(dir, yes, WhenAppClosed::Error);
        cfg.roots = AutomationRoots::new(Some(roots_dir.as_path()), Some(roots_dir.as_path())).unwrap();
        cfg.read_root = Some(roots_dir.clone());
        cfg.write_root = Some(roots_dir.clone());
        LiveBackend::new(cfg)
    };
    let mut settings = craft_control::agents::AgentSettings::default();
    settings.read_root = inside.display().to_string();
    settings.write_root = inside.display().to_string();
    write_settings(&dir, &settings, true).unwrap();
    let mut live = with_roots(&dir);
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("window ping"), "folders inside the roots: the window");

    settings.write_root = outside.display().to_string();
    write_settings(&dir, &settings, true).unwrap();
    let mut live = with_roots(&dir);
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("pong"), "a folder outside the roots: no window");
    assert!(!live.has_ui());
    let folders = live.call(FOLDERS_METHOD, json!({})).unwrap();
    assert!(Path::new(folders["write_folder"].as_str().unwrap()).ends_with("roots"), "{folders}");
}

#[test]
fn switch_off_serves_headless_without_the_apps_folders_or_a_start() {
    let dir = temp("off");
    // The person chose to start the app and set agent folders; with the switch off neither applies
    // (the app doesn't listen then either: `agents_link_follows_the_switch` in the app).
    let mut settings = craft_control::agents::AgentSettings::default();
    settings.read_root = dir.display().to_string();
    write_settings(&dir, &settings, false).unwrap();
    let mut cfg = config(&dir, no, WhenAppClosed::Launch);
    cfg.launch = Some(Box::new(|| panic!("the switch is off: the app must not be started")));
    let mut live = LiveBackend::new(cfg);
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("pong"));
    assert!(!live.has_ui());
    let folders = live.call(crate::agents::FOLDERS_METHOD, json!({})).unwrap();
    // The command gave no folders, and the app's are only for agents let in: nothing is granted.
    assert_eq!((folders["read_folder"].clone(), folders["write_folder"].clone()), (Value::Null, Value::Null), "{folders}");
    assert!(folders.get("unrestricted").is_none(), "{folders}");
}

#[test]
fn switch_on_reaches_the_window() {
    let dir = temp("on");
    let (_server, requests) = window(&dir);
    serve(requests);
    let mut live = LiveBackend::new(config(&dir, yes, WhenAppClosed::Error));
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("window ping"));
    assert!(live.has_ui());
}

/// Without the suite's AI-MCP flag the person's own consent, saved by the app (File › Options ›
/// Agents › Let AI agents use this window), makes plain `mcp` look for the open window and follow
/// the closed-app choice; off, it serves a session without a window.
#[test]
fn without_the_flag_the_saved_consent_reaches_the_window() {
    let dir = temp("consent");
    let without_flag = |connect_agents| craft_control::agents::agents_allowed(false, true, connect_agents);
    let settings = craft_control::agents::AgentSettings::default();
    write_settings(&dir, &settings, false).unwrap();
    let mut live = LiveBackend::new(config(&dir, without_flag, WhenAppClosed::Error));
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("pong"), "not let in: a session without a window");

    write_settings(&dir, &settings, true).unwrap();
    let err = LiveBackend::new(config(&dir, without_flag, WhenAppClosed::Error)).call("ping", json!({})).unwrap_err();
    assert!(err.contains("isn't running"), "let in: it looks for the window: {err}");

    let (_server, requests) = window(&dir);
    serve(requests);
    let mut live = LiveBackend::new(config(&dir, without_flag, WhenAppClosed::Error));
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("window ping"), "and reaches it once it is open");
    assert!(live.has_ui());
}

/// The consent is the person's own choice: settings saved before it (a Control Port but no
/// `connectAgents`) leave agents out; only a saved `true` lets them in.
#[test]
fn only_a_saved_yes_lets_agents_in() {
    let dir = temp("old-settings");
    std::fs::write(dir.join(crate::agents::SETTINGS_FILE), r#"{"controlPort": 4242, "allowAgentControl": true}"#).unwrap();
    let (settings, connect_agents) = read_agents_file(&dir);
    assert!(!connect_agents, "older settings don't count as consent");
    assert_eq!(settings.control_port, 4242, "and keep their port");

    write_settings(&dir, &settings, true).unwrap();
    assert!(read_agents_file(&dir).1, "a saved yes lets agents in");
}

#[test]
fn a_closed_app_follows_the_closed_app_choice() {
    let dir = temp("closed");
    // A connection file a crashed app left behind: nothing listens on its port.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    write_connection(&dir, &Connection::new(port, dir.join(TOKEN_FILE), "GridCraft test")).unwrap();
    let err = LiveBackend::new(config(&dir, yes, WhenAppClosed::Error)).call("ping", json!({})).unwrap_err();
    assert!(err.contains("isn't running"), "{err}");

    // Headless with the app's agent folders: file commands stay inside them.
    let folder = dir.join("agent folder");
    std::fs::create_dir_all(&folder).unwrap();
    let mut settings = craft_control::agents::AgentSettings::default();
    settings.read_root = folder.display().to_string();
    settings.write_root = folder.display().to_string();
    write_settings(&dir, &settings, false).unwrap();
    std::fs::write(dir.join("outside.csv"), "secret,1\n").unwrap();
    let mut live = LiveBackend::new(config(&dir, yes, WhenAppClosed::Headless));
    assert_eq!(live.call("ping", json!({})).unwrap(), json!("pong"));
    let folders = live.call(crate::agents::FOLDERS_METHOD, json!({})).unwrap();
    let shown = folders["read_folder"].as_str().unwrap();
    assert!(Path::new(shown).ends_with("agent folder"), "{folders}");
    let refused = live.call("engine.execute", json!({"command": "file.open", "params": {"path": dir.join("outside.csv")}})).unwrap_err();
    assert!(refused.contains("outside the read root"), "{refused}");
}

#[test]
fn agents_let_in_without_any_folder_may_open_and_save_nothing() {
    // Agents are let in, the app is closed, the choice is headless, and neither a folder setting nor
    // a default agent folder exists: the session gets no file access, never unconfined access.
    let dir = temp("nofolder");
    std::fs::write(
        dir.join("any.csv"),
        "secret,1
",
    )
    .unwrap();
    let mut live = LiveBackend::new(config(&dir, yes, WhenAppClosed::Headless));
    let folders = live.call(crate::agents::FOLDERS_METHOD, json!({})).unwrap();
    assert_eq!((folders["read_folder"].clone(), folders["unrestricted"].clone()), (Value::Null, Value::Null), "{folders}");
    let refused = live.call("engine.execute", json!({"command": "file.open", "params": {"path": dir.join("any.csv")}})).unwrap_err();
    assert!(refused.contains("not granted"), "{refused}");
}

#[test]
fn the_window_must_prove_it_holds_the_token_before_anything_is_sent() {
    let dir = temp("token");
    let (server, requests) = window(&dir);
    let port = server.addr.port();
    // A different token than the window's: as a program on a stale port would hold.
    let wrong = "0".repeat(64);
    let err = Window::new(port, wrong).connect().unwrap_err();
    assert!(err.contains("could not prove"), "{err}");
    assert!(requests.recv_timeout(Duration::from_millis(200)).is_err(), "no request may reach the window");

    let token = std::fs::read_to_string(dir.join(TOKEN_FILE)).unwrap().trim().to_owned();
    serve(requests);
    let mut ok = Window::new(port, token);
    assert_eq!(ok.call("ping", Value::Null).unwrap(), json!("window ping"));
}

#[test]
fn the_control_client_reaches_only_loopback() {
    // Refused before any token is read, so no token can go to another machine.
    for addr in ["192.0.2.1:7979", "example.com:7979", "[::ffff:192.0.2.1]:7979"] {
        let err = crate::agents::control_window(addr).err().unwrap();
        assert!(err.contains("not a loopback address"), "{addr}: {err}");
    }
    assert!(crate::agents::control_window("not a port").is_err());
}

#[test]
fn remote_backend_over_tcp() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use craft_automation::security::{AuthStep, ServerHandshake};

    let token = "1".repeat(64);
    let server_token = token.clone();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let mut book = crate::Headless::new();
        for id in 1..=6 {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let mut handshake = ServerHandshake::new();
            for expected in [AuthStep::Challenged, AuthStep::Authenticated] {
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                let (reply, step) = handshake.reply(&line, &server_token);
                assert_eq!(step, expected);
                writeln!(stream, "{reply}").unwrap();
                line.clear();
            }
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["id"], json!(id));
            let reply = match book.call(req["method"].as_str().unwrap(), req["params"].clone()) {
                Ok(value) => json!({"id": id, "ok": true, "result": value}),
                Err(error) => json!({"id": id, "ok": false, "error": error}),
            };
            if id == 5 {
                // The app applied the command before its reply was lost.
                assert_eq!(reply["ok"], true);
                continue;
            }
            writeln!(stream, "{reply}").unwrap();
            // Each reply is followed by closing its socket. The next MCP call must still succeed.
        }
    });

    use crate::call_tool;
    let mut window = Window::new(port, token);
    let response = call_tool(&mut window, "evaluate_formula", &json!({"formula": "=1+1"}));
    assert!(!response.is_error, "{:?}", response.content);
    let result: Value = serde_json::from_str(response.content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["result"], json!(2.0));
    let response = call_tool(&mut window, "set_cell", &json!({"cell": "A1", "input": "7"}));
    assert!(!response.is_error, "{:?}", response.content);
    let response = call_tool(&mut window, "get_cell", &json!({"cell": "A1"}));
    assert!(!response.is_error, "{:?}", response.content);
    let result: Value = serde_json::from_str(response.content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["value"], json!(7.0));
    let response = call_tool(&mut window, "execute_command", &json!({"command": "nope"}));
    assert!(response.is_error);
    assert!(response.content[0]["text"].as_str().unwrap().contains("unknown command"));
    let response = call_tool(&mut window, "set_cell", &json!({"cell": "A1", "input": "11"}));
    assert!(response.is_error);
    let message = response.content[0]["text"].as_str().unwrap();
    assert!(message.contains("the command may have run. Check the workbook before retrying"), "{message}");
    let response = call_tool(&mut window, "get_cell", &json!({"cell": "A1"}));
    assert!(!response.is_error, "{:?}", response.content);
    let result: Value = serde_json::from_str(response.content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["value"], json!(11.0));
    handle.join().unwrap();
}

#[test]
fn remote_backend_does_not_retry_a_refused_handshake() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{self, RecvTimeoutError};

    use craft_automation::security::{AuthStep, ServerHandshake};

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let (finished, done) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut attempts = 0;
        for _ in 0..2_500 {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    attempts += 1;
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    let mut line = String::new();
                    assert_ne!(BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap(), 0);
                    let (reply, step) = ServerHandshake::new().reply(&line, &"2".repeat(64));
                    assert_eq!(step, AuthStep::Challenged);
                    writeln!(stream, "{reply}").unwrap();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => match done.recv_timeout(Duration::from_millis(2)) {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => return attempts,
                    Err(RecvTimeoutError::Timeout) => {}
                },
                Err(e) => panic!("{e}"),
            }
        }
        panic!("client did not finish");
    });
    let mut window = Window::new(port, "1".repeat(64));
    let response = crate::call_tool(&mut window, "get_cell", &json!({"cell": "A1"}));
    finished.send(()).unwrap();
    assert_eq!(handle.join().unwrap(), 1);
    assert!(response.is_error);
    let message = response.content[0]["text"].as_str().unwrap();
    assert!(message.contains("handshake failed") && message.contains("the command was not sent"), "{message}");
    assert!(!message.contains("Check the workbook"), "{message}");

    let response = crate::call_tool(&mut window, "get_cell", &json!({"cell": "A1"}));
    assert!(response.is_error);
    let message = response.content[0]["text"].as_str().unwrap();
    assert!(message.contains("could not connect to the GridCraft window"), "{message}");
    assert!(!message.contains("handshake failed") && !message.contains("Check the workbook"), "{message}");
}
