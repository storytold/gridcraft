use gridcraft_core::{CellError, Value};
use serde_json::json;

use crate::parse_reply;
use crate::values::{from_json, to_json};

fn manifest(functions: serde_json::Value) -> String {
    json!({"id": "t.plugin", "name": "T", "run": {"command": "true"}, "functions": functions}).to_string()
}

#[test]
fn manifests_are_validated() {
    let m = crate::parse_manifest(&manifest(json!([{"name": "t.one", "maxArgs": 2}]))).unwrap();
    assert_eq!(m.functions[0].name, "T.ONE");
    assert_eq!((m.functions[0].min_args, m.functions[0].max_args), (0, 2));
    for bad in [
        json!([{"name": "1BAD"}]),
        json!([{"name": "BAD NAME"}]),
        json!([{"name": "T.X"}, {"name": "t.x"}]),
        json!([{"name": "T.X", "minArgs": 3, "maxArgs": 2}]),
        json!([{"name": "T.X", "maxArgs": 300}]),
    ] {
        assert!(crate::parse_manifest(&manifest(bad.clone())).is_err(), "{bad}");
    }
    assert!(crate::parse_manifest(r#"{"id": "bad id", "name": "x", "run": {"command": "x"}}"#).is_err());
    assert!(crate::parse_manifest(r#"{"id": "x", "name": "x", "run": {"command": ""}}"#).is_err());
    assert!(crate::parse_manifest("not json").is_err());
}

#[test]
fn one_manifest_serves_several_apps() {
    // WordCraft's text menu means nothing here; `uiFor.gridcraft` replaces `ui`.
    let both = json!({
        "id": "t.both", "name": "Both", "run": {"command": "true"}, "apps": ["wordcraft", "GridCraft"],
        "functions": [{"name": "T.TWICE", "minArgs": 1, "maxArgs": 1}],
        "commands": [{"id": "tidy", "label": "Tidy"}],
        "ui": {"menus": [{"menu": "text", "command": "tidy"}]},
        "uiFor": {"gridcraft": {"menus": [{"menu": "row", "command": "tidy"}]}, "wordcraft": {"menus": [{"menu": "picture", "command": "tidy"}]}}
    });
    let m = crate::parse_manifest(&both.to_string()).unwrap();
    assert_eq!(m.ui.menus.len(), 1);
    assert_eq!(m.ui.menus[0].menu, "row");
    assert!(m.is_for(crate::HOST_ID));
    let only_word = json!({"id": "t.word", "name": "Word", "run": {"command": "true"}, "apps": ["wordcraft"]});
    assert!(crate::parse_manifest(&only_word.to_string()).unwrap_err().contains("not GridCraft"));
    // Without `uiFor.gridcraft`, `ui` is this app's: another app's menu names are an error.
    let plain = json!({"id": "t.p", "name": "P", "run": {"command": "true"}, "commands": [{"id": "go", "label": "Go"}], "ui": {"menus": [{"menu": "text", "command": "go"}]}});
    assert!(crate::parse_manifest(&plain.to_string()).is_err());
}

#[test]
fn ui_declarations_must_name_the_plugins_commands() {
    let with_ui = |ui: serde_json::Value| {
        json!({"id": "t.ui", "name": "T", "run": {"command": "true"},
            "commands": [{"id": "go", "label": "Go"}], "ui": ui})
        .to_string()
    };
    let m = crate::parse_manifest(&with_ui(json!({
        "ribbon": [{"tab": "Data", "group": "Mine", "buttons": [{"command": "go", "size": "small", "params": {"n": 1}}]}],
        "menus": [{"command": "go"}, {"menu": "sheetTab", "command": "go", "label": "Go here"}]
    })))
    .unwrap();
    assert_eq!(m.ui.ribbon[0].buttons[0].size, crate::ButtonSize::Small);
    assert_eq!(m.ui.menus[0].menu, "cell");
    assert_eq!(m.ui.menus[1].menu, "sheetTab");
    assert_eq!(m.command("go").map(|c| c.label.as_str()), Some("Go"));
    for bad in [
        json!({"ribbon": [{"tab": "Data", "group": "G", "buttons": [{"command": "nope"}]}]}),
        json!({"ribbon": [{"tab": "Data", "group": "G", "buttons": []}]}),
        json!({"ribbon": [{"tab": " ", "group": "G", "buttons": [{"command": "go"}]}]}),
        json!({"ribbon": [{"tab": "Data", "group": "G", "buttons": [{"command": "go", "size": "huge"}]}]}),
        json!({"menus": [{"command": "nope"}]}),
        json!({"menus": [{"menu": "statusBar", "command": "go"}]}),
        json!({"menus": [{"command": "go", "label": "x".repeat(65)}]}),
    ] {
        assert!(crate::parse_manifest(&with_ui(bad.clone())).is_err(), "{bad}");
    }
}

#[test]
fn homepages_must_be_web_links() {
    let with = |url: &str| json!({"id": "t.home", "name": "T", "run": {"command": "true"}, "homepage": url}).to_string();
    assert_eq!(crate::parse_manifest(&with("https://example.org/doc")).unwrap().homepage, "https://example.org/doc");
    assert!(crate::parse_manifest(&with("")).is_ok());
    for bad in ["javascript:alert(1)", "file:///etc/passwd", "example.org", "https://a b"] {
        assert!(crate::parse_manifest(&with(bad)).is_err(), "{bad}");
    }
}

#[test]
fn turned_off_plugins_lose_their_functions_and_commands() {
    let m = crate::parse_manifest(
        &json!({"id": "t.toggle", "name": "T", "run": {"command": "./never-started"},
            "functions": [{"name": "TOGGLE.F"}], "commands": [{"id": "go", "label": "Go"}]})
        .to_string(),
    )
    .unwrap();
    crate::install(m, std::env::temp_dir()).unwrap();
    assert!(gridcraft_calc::is_known_function("TOGGLE.F"));
    assert_eq!(crate::set_enabled("t.toggle", false), Ok(true));
    assert_eq!(crate::set_enabled("t.toggle", false), Ok(false));
    assert!(!gridcraft_calc::is_known_function("TOGGLE.F"));
    assert_eq!(crate::get("t.toggle").map(|p| p.status()), Some("off".into()));
    assert!(crate::run_command("t.toggle", "go", json!({}), json!({})).unwrap_err().contains("turned off"));
    assert_eq!(crate::set_enabled("t.toggle", true), Ok(true));
    assert!(gridcraft_calc::is_known_function("TOGGLE.F"));
    // Off, its function name is free; another plugin taking it blocks turning it back on.
    crate::set_enabled("t.toggle", false).unwrap();
    let other =
        crate::parse_manifest(&json!({"id": "t.toggle2", "name": "T2", "run": {"command": "x"}, "functions": [{"name": "TOGGLE.F"}]}).to_string())
            .unwrap();
    crate::install(other, std::env::temp_dir()).unwrap();
    assert!(crate::set_enabled("t.toggle", true).is_err());
    assert!(crate::unload("t.toggle"));
    assert!(gridcraft_calc::is_known_function("TOGGLE.F"), "unloading the off plugin leaves the other's function");
    assert!(crate::unload("t.toggle2"));
    assert!(crate::set_enabled("t.toggle", true).is_err());
}

#[test]
fn built_in_function_names_are_refused() {
    let m = crate::parse_manifest(&manifest(json!([{"name": "SUM"}]))).unwrap();
    let e = crate::install(m, std::env::temp_dir()).err().unwrap();
    assert!(e.contains("built-in"), "{e}");
}

#[test]
fn values_round_trip() {
    let arr = from_json(&json!([[1, "a"], [true, {"error": "#N/A"}]]));
    let Value::Array(a) = &arr else { panic!("{arr:?}") };
    assert_eq!((a.rows, a.cols), (2, 2));
    assert_eq!(a.get(1, 1), Some(&Value::Error(CellError::NA)));
    assert_eq!(to_json(&arr), json!([[1.0, "a"], [true, {"error": "#N/A"}]]));
    assert_eq!(from_json(&json!(null)), Value::Empty);
    assert_eq!(from_json(&json!({"error": "#nope"})), Value::Error(CellError::Value));
    assert_eq!(from_json(&json!({"x": 1})), Value::Error(CellError::Value));
    assert_eq!(from_json(&json!([])), Value::Error(CellError::Calc));
    assert_eq!(from_json(&json!([[]])), Value::Error(CellError::Calc));
    assert_eq!(from_json(&json!([[[1]]])), from_json(&json!([[{"error": "#VALUE!"}]])));
    // A flat list is a row; ragged rows are padded with #N/A.
    let Value::Array(row) = from_json(&json!([1, 2, 3])) else { panic!() };
    assert_eq!((row.rows, row.cols), (1, 3));
    let Value::Array(r) = from_json(&json!([[1], [2, 3]])) else { panic!() };
    assert_eq!(r.get(0, 1), Some(&Value::Error(CellError::NA)));
    // Text is capped at Excel's 32,767 characters.
    let Value::Text(t) = from_json(&json!("é".repeat(40_000))) else { panic!() };
    assert_eq!(t.chars().count(), 32_767);
}

#[test]
fn command_replies_are_checked() {
    let r = parse_reply(json!({"commands": [{"command": "cell.set", "params": {"cell": "A1"}}], "message": "hi"})).unwrap();
    assert_eq!(r.commands.len(), 1);
    assert_eq!(r.message.as_deref(), Some("hi"));
    assert!(parse_reply(json!({"commands": {}})).is_err());
    assert!(parse_reply(json!({"commands": [{"params": {}}]})).is_err());
    assert!(parse_reply(json!(null)).unwrap().commands.is_empty());
}

mod protocol_1_2 {
    use serde_json::{Map, json};

    use crate::dialog::{Content, Dialog, FieldKind, OpenRequest};
    use crate::parse_reply;

    #[test]
    fn manifests_declare_events() {
        let m = crate::parse_manifest(
            &json!({"id": "t.ev", "name": "Ev", "run": {"command": "true"}, "events": ["documentSaved", "documentClosed", "somethingLater"]})
                .to_string(),
        )
        .unwrap();
        assert_eq!(m.events, ["documentSaved", "documentClosed", "somethingLater"], "names this host doesn't know are kept and ignored");
        let none = crate::parse_manifest(&json!({"id": "t.ev", "name": "Ev", "run": {"command": "true"}}).to_string()).unwrap();
        assert!(none.events.is_empty());
        assert!(
            crate::parse_manifest(&json!({"id": "t.ev", "name": "Ev", "run": {"command": "true"}, "events": "documentSaved"}).to_string()).is_err()
        );
        assert!(crate::FEATURES.contains(&"dialogs") && crate::FEATURES.contains(&"events"));
    }

    #[test]
    fn list_dialogs_are_validated_and_truncated() {
        let items: Vec<_> = (0..10_050).map(|i| json!({"id": format!("/f/{i}"), "label": format!("File {i}"), "icon": "workbook"})).collect();
        let d = Dialog::parse(&json!({
            "title": "t".repeat(300),
            "kind": "list",
            "prompt": "p".repeat(5000),
            "items": items,
            "command": "browse",
            "params": {"account": "me"},
            "buttons": (0..6).map(|i| json!({"label": format!("B{i}"), "command": "browse", "params": {"n": i}})).collect::<Vec<_>>(),
        }))
        .unwrap();
        assert_eq!(d.title.chars().count(), 200);
        assert_eq!(d.prompt.chars().count(), 4000);
        assert_eq!(d.ok_label, "OK");
        assert_eq!(d.buttons.len(), 4);
        let Content::List { items, multi } = &d.content else { panic!("a list") };
        assert_eq!(items.len(), 10_000);
        assert!(!multi);
        assert_eq!(items[3].label, "File 3");
        // OK runs the command with the dialog's params plus the item.
        assert_eq!(d.ok_params(&["/f/3".into()], &Map::new()), json!({"account": "me", "id": "/f/3"}));
        // A button gets its own params, plus the selection when there is one.
        assert_eq!(d.button_params(1, &[], &Map::new()), Some(("browse".into(), json!({"n": 1}))));
        assert_eq!(d.button_params(1, &["/f/1".into()], &Map::new()), Some(("browse".into(), json!({"n": 1, "id": "/f/1"}))));
        assert_eq!(d.button_params(9, &[], &Map::new()), None);
        // Long texts are cut, ids at 4,096 characters.
        let long = Dialog::parse(&json!({"kind": "list", "command": "go", "multi": true,
            "items": [{"id": "i".repeat(5000), "label": "l".repeat(300), "detail": "d".repeat(300)}]}))
        .unwrap();
        let Content::List { items, multi } = &long.content else { panic!("a list") };
        assert!(multi);
        assert_eq!((items[0].id.len(), items[0].label.len(), items[0].detail.len()), (4096, 256, 256));
        assert_eq!(long.ok_params(&["a".into(), "b".into()], &Map::new()), json!({"ids": ["a", "b"]}));
        // The normalized form round-trips.
        assert_eq!(Dialog::parse(&d.to_json()).unwrap(), d);
    }

    #[test]
    fn form_and_message_dialogs() {
        let d = Dialog::parse(&json!({
            "title": "Sign in", "kind": "form", "command": "login", "okLabel": "Sign In",
            "fields": [
                {"id": "server", "label": "Server", "value": "https://cloud.example"},
                {"id": "password", "label": "Password", "kind": "secret"},
                {"id": "port", "label": "Port", "kind": "number", "value": "443"},
                {"id": "remember", "label": "Remember", "kind": "checkbox", "value": true},
                {"id": "mode", "label": "Mode", "kind": "choice", "value": "nope", "options": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}]}
            ]
        }))
        .unwrap();
        let Content::Form { fields } = &d.content else { panic!("a form") };
        assert_eq!(
            fields.iter().map(|f| f.kind).collect::<Vec<_>>(),
            [FieldKind::Text, FieldKind::Secret, FieldKind::Number, FieldKind::Checkbox, FieldKind::Choice]
        );
        assert_eq!(fields[1].value, json!(""));
        assert_eq!(fields[2].value, json!(443.0));
        assert_eq!(fields[4].value, json!("a"), "an unknown choice falls back to the first option");
        let mut values = Map::new();
        values.insert("server".into(), json!("x"));
        assert_eq!(d.ok_params(&[], &values), json!({"fields": {"server": "x"}}));
        let many: Vec<_> = (0..20).map(|i| json!({"id": format!("f{i}")})).collect();
        let Content::Form { fields } = Dialog::parse(&json!({"kind": "form", "command": "go", "fields": many})).unwrap().content else {
            panic!("a form")
        };
        assert_eq!(fields.len(), 16);

        // A message needs no command: OK just closes.
        let m = Dialog::parse(&json!({"kind": "message", "title": "Done", "prompt": "Uploaded.\nAll good."})).unwrap();
        assert_eq!(m.command, None);
        assert_eq!(m.commands().count(), 0);
    }

    #[test]
    fn malformed_dialogs_are_errors() {
        for bad in [
            json!("a dialog"),
            json!({"title": "No kind", "command": "go"}),
            json!({"kind": "web", "command": "go"}),
            json!({"kind": "list"}),
            json!({"kind": "list", "command": "go", "items": "nope"}),
            json!({"kind": "list", "command": "go", "items": [{"label": "no id"}]}),
            json!({"kind": "list", "command": "go", "items": [3]}),
            json!({"kind": "list", "command": "bad command", "items": []}),
            json!({"kind": "list", "command": "go", "params": [1, 2]}),
            json!({"kind": "list", "command": "go", "multi": "yes"}),
            json!({"kind": "form", "command": "go", "fields": [{"id": "x", "kind": "slider"}]}),
            json!({"kind": "form", "command": "go", "fields": [{"label": "no id"}]}),
            json!({"kind": "form", "command": "go", "fields": [{"id": "x", "kind": "checkbox", "value": "yes"}]}),
            json!({"kind": "message", "buttons": [{"label": "Retry"}]}),
            json!({"kind": "message", "buttons": [{"command": "go"}]}),
            json!({"kind": "message", "title": 7}),
        ] {
            assert!(Dialog::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn open_requests_are_checked() {
        let o = OpenRequest::parse(&json!({"path": "/tmp/a.xlsx", "label": "x".repeat(300), "readOnly": true})).unwrap();
        assert_eq!((o.path.as_str(), o.label.as_ref().map(|l| l.chars().count()), o.read_only), ("/tmp/a.xlsx", Some(200), true));
        assert_eq!(OpenRequest::parse(&json!({"path": "/tmp/a.xlsx"})).unwrap().label, None);
        for bad in [
            json!("/tmp/a.xlsx"),
            json!({}),
            json!({"path": ""}),
            json!({"path": 3}),
            json!({"path": "/a\u{0}b.xlsx"}),
            json!({"path": "/a.xlsx", "readOnly": 1}),
        ] {
            assert!(OpenRequest::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn replies_carry_open_and_dialog() {
        let r = parse_reply(json!({"open": {"path": "/tmp/b.xlsx"}, "dialog": {"kind": "message", "prompt": "hi"}, "message": "m"})).unwrap();
        assert_eq!(r.open.map(|o| o.path), Some("/tmp/b.xlsx".into()));
        assert!(matches!(r.dialog.map(|d| d.content), Some(Content::Message)));
        assert!(parse_reply(json!({"dialog": {"kind": "nope"}})).is_err());
        assert!(parse_reply(json!({"open": {"label": "no path"}})).is_err());
        let plain = parse_reply(json!({"open": null, "dialog": null})).unwrap();
        assert!(plain.open.is_none() && plain.dialog.is_none());
    }

    #[test]
    fn events_refuse_host_sync() {
        let e = crate::events::host_during_event("t.p", "documentSaved", "host/sync", &json!({"actions": []})).unwrap_err();
        assert_eq!(e.data["code"], "AccessDenied");
        assert!(crate::events::host_during_event("t.p", "documentSaved", "host/vbaProject/set", &json!({})).is_err());
        assert_eq!(crate::events::host_during_event("t.p", "documentSaved", "host/log", &json!({"text": "hi"})).unwrap(), json!({}));
        assert_eq!(crate::events::host_during_event("t.p", "documentSaved", "host/nope", &json!({})).unwrap_err().code, -32601);
        assert_eq!(crate::events::timeout("documentClosed").as_secs(), 5);
        assert_eq!(crate::events::timeout("documentSaved").as_secs(), 30);
    }

    #[test]
    fn the_host_language_is_a_tag() {
        crate::set_host_language("pt-BR; rm -rf /");
        assert_eq!(crate::host_language(), "pt-BRrm-rf");
        crate::set_host_language("it");
        assert_eq!(crate::host_language(), "it");
    }
}

// ---------------------------------------------------------------- requirements (manifest 1.3)

mod requirements {
    use serde_json::json;

    fn add(id: &str, version: &str, extra: serde_json::Value) {
        let mut m = json!({"id": id, "name": id.rsplit('.').next().unwrap_or(id), "version": version, "run": {"command": "./not-started"}});
        if let (Some(m), Some(extra)) = (m.as_object_mut(), extra.as_object()) {
            m.extend(extra.clone());
        }
        crate::install(crate::parse_manifest(&m.to_string()).unwrap(), std::env::temp_dir()).unwrap();
    }

    fn messages(id: &str) -> Vec<String> {
        crate::get(id).unwrap().blocked_by().iter().map(|b| b.message.clone()).collect()
    }

    #[test]
    fn blocked_add_ins_lose_their_functions_until_what_they_need_arrives() {
        let reports = blocked_while_what_it_needs_is_missing();
        let newer = unblocked_once_it_arrives_in_range(&reports);
        assert_eq!(crate::conflicts(&newer).len(), 1);
        blocked_again_when_it_is_off_failed_or_gone(&reports);
    }

    fn blocked_while_what_it_needs_is_missing() -> std::sync::Arc<crate::Plugin> {
        add(
            "t.req.reports",
            "1.4.0",
            json!({"functions": [{"name": "REQTEST.REPORT"}], "commands": [{"id": "go", "label": "Go"}],
                   "requires": {"addins": [{"id": "t.req.vba", "version": "^0.1.4", "github": "sirmmo/craft-vba", "why": "Runs the report macros"}]}}),
        );
        let reports = crate::get("t.req.reports").unwrap();
        assert_eq!(reports.state(), "blocked");
        assert!(!reports.active() && reports.enabled());
        assert_eq!(messages("t.req.reports"), ["Needs craft-vba, which isn't installed"]);
        assert!(!gridcraft_calc::is_known_function("REQTEST.REPORT"), "a blocked add-in's functions are absent");
        assert!(crate::run_command("t.req.reports", "go", json!({}), json!({})).unwrap_err().contains("blocked"));
        let info = reports.info();
        assert_eq!(info["state"], "blocked");
        assert_eq!(info["blockedBy"][0]["kind"], "addin");
        assert_eq!(info["blockedBy"][0]["id"], "t.req.vba");
        assert_eq!(info["requires"]["addins"][0]["github"], "sirmmo/craft-vba");
        assert!(reports.status().starts_with("blocked: "));
        let missing = crate::missing("t.req.reports");
        assert_eq!((missing.len(), missing[0].name.as_str(), missing[0].version.as_str()), (1, "craft-vba", "^0.1.4"));
        reports
    }

    fn unblocked_once_it_arrives_in_range(reports: &crate::Plugin) -> crate::Manifest {
        // Out of range: still blocked; an update out of range conflicts.
        add("t.req.vba", "0.1.3", json!({}));
        assert_eq!(messages("t.req.reports"), ["Needs vba ^0.1.4 (installed: 0.1.3)"]);
        let newer =
            crate::parse_manifest(&json!({"id": "t.req.vba", "name": "vba", "version": "0.2.0", "run": {"command": "x"}}).to_string()).unwrap();
        assert_eq!(crate::conflicts(&newer).len(), 1, "0.2.0 doesn't suit reports either");

        // In range: unblocked without a restart, its functions back.
        add("t.req.vba", "0.1.5", json!({}));
        assert!(reports.active(), "{:?}", messages("t.req.reports"));
        assert_eq!(reports.state(), "loaded");
        assert!(gridcraft_calc::is_known_function("REQTEST.REPORT"));
        assert_eq!(crate::required_by("t.req.vba"), ["t.req.reports"]);
        assert_eq!(crate::get("t.req.vba").unwrap().info()["requiredBy"], json!(["t.req.reports"]));
        let order = crate::start_order();
        let at = |id: &str| order.iter().position(|x| x == id).unwrap();
        assert!(at("t.req.vba") < at("t.req.reports"), "{order:?}");
        let c = crate::conflicts(&newer);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].message, "reports needs vba ^0.1.4; 0.2.0 doesn't match");
        let tree = crate::requirements("t.req.reports").unwrap();
        assert_eq!(tree["satisfied"], true);
        assert_eq!((tree["tree"][0]["have"].as_str(), tree["tree"][0]["state"].as_str()), (Some("0.1.5"), Some("loaded")));
        newer
    }

    fn blocked_again_when_it_is_off_failed_or_gone(reports: &crate::Plugin) {
        // Turning the required one off blocks the dependent; back on unblocks it.
        assert_eq!(crate::dependents("t.req.vba"), ["t.req.reports"]);
        crate::set_enabled("t.req.vba", false).unwrap();
        assert_eq!(messages("t.req.reports"), ["Needs vba, which is turned off"]);
        assert!(!gridcraft_calc::is_known_function("REQTEST.REPORT"));
        crate::set_enabled("t.req.vba", true).unwrap();
        assert!(reports.active());
        // A required add-in that fails for good blocks its dependents too.
        crate::get("t.req.vba").unwrap().fail("flooded the app");
        assert_eq!(messages("t.req.reports"), ["Needs vba, which has failed"]);
        crate::set_enabled("t.req.vba", false).unwrap();
        crate::set_enabled("t.req.vba", true).unwrap();
        assert!(reports.active(), "turning it off and on gives it a fresh start");

        // Unloading it blocks the dependent again.
        assert!(crate::unload("t.req.vba"));
        assert_eq!(messages("t.req.reports"), ["Needs craft-vba, which isn't installed"]);
        let tree = crate::requirements("t.req.reports").unwrap();
        assert_eq!((tree["satisfied"].as_bool(), tree["tree"][0]["state"].as_str()), (Some(false), Some("missing")));
        assert!(crate::unload("t.req.reports"));
        assert!(!gridcraft_calc::is_known_function("REQTEST.REPORT"));
    }

    #[test]
    fn app_and_protocol_requirements_are_checked_against_this_host() {
        add(
            "t.req.future",
            "1.0.0",
            json!({"requires": {"apps": {"gridcraft": ">=99.0"}, "protocol": ">=9.0", "features": ["dialogs", "telepathy"]}}),
        );
        let why = messages("t.req.future");
        assert_eq!(why.len(), 3, "{why:?}");
        assert!(why[0].starts_with("Needs GridCraft 99.0 or later (this is "), "{why:?}");
        assert_eq!(why[1], "Needs plugin protocol 9.0 or later (this GridCraft has 2.2)");
        assert_eq!(why[2], "Needs `telepathy`, which this GridCraft doesn't have");
        add(
            "t.req.today",
            "1.0.0",
            json!({"requires": {"apps": {"gridcraft": ">=0.1", "deckcraft": ">=99"}, "protocol": ">=1.2", "features": ["dialogs", "push"]}}),
        );
        assert!(crate::get("t.req.today").unwrap().active());
        assert!(crate::unload("t.req.future") && crate::unload("t.req.today"));
    }

    #[test]
    fn cycles_block_and_unloading_breaks_them() {
        add("t.req.cyc-a", "1.0.0", json!({"requires": {"addins": [{"id": "t.req.cyc-b"}]}}));
        add("t.req.cyc-b", "1.0.0", json!({"requires": {"addins": [{"id": "t.req.cyc-a"}]}}));
        assert_eq!(messages("t.req.cyc-a"), ["Requirement cycle: cyc-a → cyc-b → cyc-a"]);
        assert_eq!(crate::get("t.req.cyc-b").unwrap().blocked_by()[0].kind, crate::requires::Kind::Cycle);
        assert!(crate::unload("t.req.cyc-b"));
        assert_eq!(messages("t.req.cyc-a"), ["Needs t.req.cyc-b, which isn't installed"]);
        assert!(crate::unload("t.req.cyc-a"));
    }
}

#[test]
fn explicit_blanks_in_results() {
    use crate::values::from_json_result;
    // `null` is an empty value (the cell shows 0), with no explicit blanks.
    assert_eq!(from_json_result(&json!(null)), (Value::Empty, false));
    assert_eq!(from_json_result(&json!(3)), (Value::Number(3.0), false));
    // `{"empty": true}` is a blank; `{"empty": false}` and other objects are #VALUE!.
    assert_eq!(from_json_result(&json!({"empty": true})), (Value::Empty, true));
    assert_eq!(from_json(&json!({"empty": false})), Value::Error(CellError::Value));
    assert_eq!(from_json(&json!({"empty": true, "error": "#N/A"})), Value::Error(CellError::NA));
    // With explicit blanks, the nulls of the same result become 0; ragged rows still pad with #N/A.
    let (v, blanks) = from_json_result(&json!([[{"empty": true}, null], [1]]));
    assert!(blanks);
    let Value::Array(a) = v else { panic!("an array") };
    assert_eq!(a.data, vec![Value::Empty, Value::Number(0.0), Value::Number(1.0), Value::Error(CellError::NA)]);
    let (v, _) = from_json_result(&json!([null, {"empty": true}]));
    let Value::Array(a) = v else { panic!("an array") };
    assert_eq!(a.data, vec![Value::Number(0.0), Value::Empty]);
}

#[test]
fn multiline_fields_are_bounded() {
    use crate::dialog::{Content, Dialog, MAX_FIELD_TEXT, MAX_MULTILINE_TEXT};
    let long = "x".repeat(MAX_MULTILINE_TEXT + 10);
    let d = Dialog::parse(&json!({"kind": "form", "command": "go", "fields": [
        {"id": "code", "code": true, "value": long, "rows": 1},
        {"id": "one", "value": long},
        {"id": "secret", "kind": "secret", "multiline": true},
    ]}))
    .unwrap();
    let Content::Form { fields } = &d.content else { panic!("a form") };
    assert!(fields[0].multiline && fields[0].code, "code implies multi-line");
    assert_eq!(fields[0].rows, 2);
    assert_eq!(fields[0].value.as_str().unwrap().chars().count(), MAX_MULTILINE_TEXT);
    assert!(!fields[1].multiline);
    assert_eq!(fields[1].value.as_str().unwrap().chars().count(), MAX_FIELD_TEXT);
    assert!(!fields[2].multiline, "a password box stays on one line");
    assert!(Dialog::parse(&json!({"kind": "form", "command": "go", "fields": [{"id": "a", "multiline": "yes"}]})).is_err());
    assert!(Dialog::parse(&json!({"kind": "form", "command": "go", "fields": [{"id": "a", "rows": "many"}]})).is_err());
}
