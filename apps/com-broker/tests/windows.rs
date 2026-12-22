//! Real Windows acceptance checks. Never substituted with the portable fixture backend.
#[cfg(windows)]
#[test]
#[ignore = "requires Windows with the registered VBScript.RegExp COM class"]
fn real_windows_regexp_through_the_isolated_broker() {
    use gridcraft_vba_bridge::automation_process::Client;
    use serde_json::json;
    let broker = std::env::var_os("GRIDCRAFT_TEST_COM_BROKER")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_gridcraft-com-broker").into());
    let (mut c, platform) = Client::start(&broker, &json!(["VBScript.RegExp"])).unwrap();
    assert_eq!(platform, "windows-idispatch");
    let root = c.request(json!({"op":"create","progid":"VBScript.RegExp"})).unwrap()["remote"].as_u64().unwrap();
    c.request(json!({"op":"invoke","object":root,"member":"Pattern","args":[],"value":"[0-9]+"})).unwrap();
    assert_eq!(c.request(json!({"op":"invoke","object":root,"member":"Test","args":["abc42"]})).unwrap(), true);
    assert_eq!(c.request(json!({"op":"invoke","object":root,"member":"Replace","args":["abc42","#"]})).unwrap(), "abc#");
    let matches = c.request(json!({"op":"invoke","object":root,"member":"Execute","args":["abc42"]})).unwrap()["remote"].as_u64().unwrap();
    assert_eq!(c.request(json!({"op":"invoke","object":matches,"member":"Count","args":[]})).unwrap(), 1);
    let item = c.request(json!({"op":"invoke","object":matches,"member":"Item","args":[0]})).unwrap()["remote"].as_u64().unwrap();
    assert_eq!(c.request(json!({"op":"invoke","object":item,"member":"Value","args":[]})).unwrap(), "42");
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows with Scripting.Dictionary registered"]
fn real_windows_indexed_putref_and_nothing() {
    use gridcraft_vba_bridge::automation_process::Client;
    use serde_json::json;
    let broker = std::env::var_os("GRIDCRAFT_TEST_COM_BROKER")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_gridcraft-com-broker").into());
    let (mut client, platform) = Client::start(&broker, &json!(["Scripting.Dictionary"])).unwrap();
    assert_eq!(platform, "windows-idispatch");
    let root = client.request(json!({"op":"create","progid":"Scripting.Dictionary"})).unwrap()["remote"].as_u64().unwrap();
    let child = client.request(json!({"op":"create","progid":"Scripting.Dictionary"})).unwrap()["remote"].as_u64().unwrap();
    assert_ne!(root, child);
    client.request(json!({"op":"invoke","object":root,"member":"Item","args":["link"],"value":{"remote":child},"invokeKind":"set"})).unwrap();
    assert_eq!(
        client.request(json!({"op":"invoke","object":root,"member":"Item","args":["link"],"invokeKind":"get"})).unwrap(),
        json!({"remote":child})
    );
    client.request(json!({"op":"invoke","object":root,"member":"Item","args":["link"],"value":{"nothing":true},"invokeKind":"set"})).unwrap();
    assert_eq!(
        client.request(json!({"op":"invoke","object":root,"member":"Item","args":["link"],"invokeKind":"get"})).unwrap(),
        json!({"nothing":true})
    );
    client.request(json!({"op":"invoke","object":root,"member":"Item","args":["scalar"],"value":42,"invokeKind":"let"})).unwrap();
    assert_eq!(client.request(json!({"op":"invoke","object":root,"member":"Item","args":["scalar"],"invokeKind":"get"})).unwrap(), 42);
}

#[cfg(windows)]
#[test]
#[ignore = "requires an existing Excel.Application registered in the running object table"]
fn real_windows_getobject_active_excel() {
    use gridcraft_vba_bridge::automation_process::Client;
    use serde_json::json;
    let broker = std::env::var_os("GRIDCRAFT_TEST_COM_BROKER")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_gridcraft-com-broker").into());
    let (mut client, _) = Client::start(&broker, &json!(["Excel.Application"])).unwrap();
    let first = client.request(json!({"op":"attach","progid":"Excel.Application"})).unwrap();
    assert_eq!(client.request(json!({"op":"attach","progid":"Excel.Application"})).unwrap(), first);
    let root = first["remote"].as_u64().unwrap();
    assert!(client.request(json!({"op":"invoke","object":root,"member":"Name","args":[],"invokeKind":"get"})).unwrap().as_str().is_some());
    // Never call Quit on the user's existing Excel process.
}

#[cfg(windows)]
#[test]
#[ignore = "requires GRIDCRAFT_TEST_COM_FILE and GRIDCRAFT_TEST_COM_FILE_PROGID for a disposable Windows OLE document"]
fn real_windows_getobject_file_moniker() {
    use gridcraft_vba_bridge::automation_process::Client;
    use serde_json::json;
    let broker = std::env::var_os("GRIDCRAFT_TEST_COM_BROKER")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_gridcraft-com-broker").into());
    let file = std::env::var("GRIDCRAFT_TEST_COM_FILE").unwrap();
    let class = std::env::var("GRIDCRAFT_TEST_COM_FILE_PROGID").unwrap();
    let (mut client, _) = Client::start(&broker, &json!({"progIds":[class],"files":[file]})).unwrap();
    let inferred = client.request(json!({"op":"bind","path":file})).unwrap();
    assert!(inferred["remote"].as_u64().is_some());
    let explicit = client.request(json!({"op":"bind","path":file,"progid":class})).unwrap();
    assert_eq!(explicit, inferred);
    // Binding can start the registered application. No save/close/quit is issued.
}
