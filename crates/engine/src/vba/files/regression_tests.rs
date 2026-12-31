use super::*;
fn path(name: &str) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::Builder::new().prefix("gridcraft-v44-").tempdir().unwrap();
    let path = directory.path().join(format!("{name}.bin"));
    std::fs::write(&path, b"ORIGINAL").unwrap();
    (directory, path)
}
fn configured(path: &std::path::Path) -> State {
    let mut state = State::default();
    state.configure(1, &json!({"path":path,"writable":true})).unwrap();
    state
}
fn open(state: &mut State, path: &std::path::Path, mode: &str, access: &str, lock: &str, number: u16) -> Json {
    state.call(1, &json!({"op":"open","path":path,"mode":mode,"access":access,"lock":lock,"number":number}))
}

#[test]
fn refused_open_preserves_bytes_channels_and_freefile() {
    let (_directory, path) = path("refused");
    let mut state = configured(&path);
    let mut guard = File::options().read(true).write(true).open(&path).unwrap();
    guard.try_lock().unwrap();
    for (mode, access) in [("output", "write"), ("binary", "readwrite")] {
        assert_eq!(open(&mut state, &path, mode, access, "lockreadwrite", 1)["error"]["number"], 70);
        let mut original = Vec::new();
        guard.seek(SeekFrom::Start(0)).unwrap();
        guard.read_to_end(&mut original).unwrap();
        assert_eq!(original, b"ORIGINAL");
        assert_eq!(state.status(1)["openFiles"], 0);
        assert_eq!(state.call(1, &json!({"op":"freefile"})), 1);
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["error"]["number"], 52);
    }
    guard.unlock().unwrap();
    assert!(open(&mut state, &path, "output", "write", "lockreadwrite", 1).is_null());
    state.close(1);
    assert!(std::fs::read(&path).unwrap().is_empty());
    drop(guard);
    std::fs::remove_file(path).unwrap();
}

fn child(path: &std::path::Path, mut request: Json, expected: i32) {
    request["path"] = json!(path);
    request["expected"] = json!(expected);
    let (_, module) = module_path!().split_once("::").unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", &format!("{module}::sharing_child"), "--nocapture"])
        .env("GRIDCRAFT_V44_SHARING_TEST", request.to_string())
        .output()
        .unwrap();
    assert!(result.status.success(), "{request}: {} {}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    let marker = if request["exitWithoutDrop"] == true { "LEASE_ACQUIRED_EXIT" } else { "1 passed" };
    assert!(String::from_utf8_lossy(&result.stdout).contains(marker), "Subprocess fixture did not execute: {request}");
}

#[test]
#[ignore = "only invoked with an explicit parent subprocess fixture"]
fn sharing_child() {
    let request: Json = serde_json::from_str(&std::env::var("GRIDCRAFT_V44_SHARING_TEST").unwrap()).unwrap();
    let path = PathBuf::from(request["path"].as_str().unwrap());
    let mut state = configured(&path);
    let mut params = request.clone();
    params["op"] = json!("open");
    params["number"] = json!(1);
    let result = state.call(1, &params);
    if request["expected"] == 0 {
        assert!(result.is_null(), "{result}");
        if request["access"] == "write" || request["access"] == "readwrite" {
            let op = if matches!(request["mode"].as_str(), Some("output" | "append")) { "print" } else { "write" };
            assert!(state.call(1, &json!({"op":op,"number":1,"data":"Wg=="})).is_null());
        }
        if request["exitWithoutDrop"] == true {
            println!("LEASE_ACQUIRED_EXIT");
            std::io::stdout().flush().unwrap();
            std::process::exit(0);
        }
    } else {
        assert_eq!(result["error"]["number"], request["expected"], "{result}");
        assert_eq!(state.status(1)["openFiles"], 0);
    }
}

#[test]
fn sharing_matrix_is_symmetric_across_real_processes() {
    let (_directory, path) = path("matrix");
    for access in ["read", "write", "readwrite"] {
        for lock in ["shared", "lockread", "lockwrite", "lockreadwrite"] {
            let mut state = configured(&path);
            assert!(open(&mut state, &path, "binary", access, lock, 1).is_null());
            for other_access in ["read", "write", "readwrite"] {
                for other_lock in ["shared", "lockread", "lockwrite", "lockreadwrite"] {
                    let a = Lock::parse(lock).unwrap();
                    let b = Lock::parse(other_lock).unwrap();
                    let denied = a.denies(other_access != "write", other_access != "read") || b.denies(access != "write", access != "read");
                    child(&path, json!({"mode":"binary","access":other_access,"lock":other_lock}), if denied { 70 } else { 0 });
                }
            }
            state.close(1);
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn failed_open_and_partial_close_preserve_surviving_leases() {
    let (_directory, path) = path("survivor");
    let mut state = configured(&path);
    assert!(open(&mut state, &path, "binary", "read", "lockwrite", 1).is_null());
    assert!(open(&mut state, &path, "binary", "read", "shared", 2).is_null());
    assert_eq!(open(&mut state, &path, "binary", "write", "shared", 3)["error"]["number"], 70);
    assert_eq!(state.status(1)["openFiles"], 2);
    assert_eq!(state.call(1, &json!({"op":"freefile"})), 3);
    state.call(1, &json!({"op":"close","number":2}));
    child(&path, json!({"mode":"binary","access":"write","lock":"shared"}), 70);
    child(&path, json!({"mode":"binary","access":"read","lock":"shared"}), 0);
    state.reset(1);
    child(&path, json!({"mode":"binary","access":"write","lock":"shared"}), 0);
    state.close(1);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn sequential_conflicts_and_process_exit_release_leases() {
    let (_directory, path) = path("exit");
    for mode in ["output", "append"] {
        let mut state = configured(&path);
        let result = open(&mut state, &path, mode, "write", "shared", 1);
        assert!(result.is_null(), "{result}");
        child(&path, json!({"mode":"binary","access":"read","lock":"shared"}), 55);
        state.close(1);
    }
    child(&path, json!({"mode":"binary","access":"readwrite","lock":"lockreadwrite","exitWithoutDrop":true}), 0);
    let mut state = configured(&path);
    assert!(open(&mut state, &path, "binary", "readwrite", "shared", 1).is_null());
    state.close(1);
    child(&path, json!({"mode":"append","access":"write","lock":"shared"}), 0);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn width_preserves_existing_cr_lf_and_crlf_at_boundaries() {
    let (_directory, path) = path("newlines");
    let mut state = configured(&path);
    for (bytes, expected) in
        [(b"ab\r\ncd".as_slice(), b"ab\r\ncd".as_slice()), (b"abcde\r\nxy", b"abcde\r\nxy"), (b"abcde\rfghij\nklmnop", b"abcde\rfghij\nklmno\r\np")]
    {
        assert!(open(&mut state, &path, "output", "write", "shared", 1).is_null());
        state.call(1, &json!({"op":"width","number":1,"width":5}));
        assert!(state.call(1, &json!({"op":"print","number":1,"data":crate::io::base64_encode(bytes),"wrap":"chars"})).is_null());
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        state.call(1, &json!({"op":"close","all":true}));
    }
    state.close(1);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn input_eof_does_not_advance_but_last_byte_delimiters_work() {
    let (_directory, path) = path("input-eof");
    for bytes in [b"123".as_slice(), b"abc", b"\"abc", b"#TRUE"] {
        std::fs::write(&path, bytes).unwrap();
        let mut state = configured(&path);
        assert!(open(&mut state, &path, "input", "read", "shared", 1).is_null());
        assert_eq!(state.call(1, &json!({"op":"field","number":1}))["error"]["number"], 62);
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["position"], 1);
    }
    for bytes in [b"123,".as_slice(), b"123\r", b"123\n", b"123\r\n", b"\"abc\"", b"#TRUE#"] {
        std::fs::write(&path, bytes).unwrap();
        let mut state = configured(&path);
        assert!(open(&mut state, &path, "input", "read", "shared", 1).is_null());
        let field = state.call(1, &json!({"op":"field","number":1}));
        assert!(field.get("error").is_none(), "{field}");
        assert_eq!(state.call(1, &json!({"op":"info","number":1}))["position"], 1);
        assert!(state.call(1, &json!({"op":"advanceField","number":1,"count":field["consumed"]})).is_null());
    }
    std::fs::remove_file(path).unwrap();
}
