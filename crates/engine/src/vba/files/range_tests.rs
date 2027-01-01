use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
static SERIAL: AtomicU64 = AtomicU64::new(0);
fn path() -> PathBuf {
    let p = std::env::temp_dir().join(format!("gridcraft-ranges48-{}-{}.bin", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&p, b"0123456789abcdef").unwrap();
    p
}
fn configured(path: &std::path::Path, writable: bool) -> State {
    let mut s = State::default();
    s.configure(1, &json!({"path":path,"writable":writable})).unwrap();
    s
}
fn open(s: &mut State, path: &std::path::Path, n: u16, mode: &str) -> Json {
    s.call(1,&json!({"op":"open","number":n,"path":path,"mode":mode,"access":if mode=="input"{"read"}else if mode=="output"||mode=="append"{"write"}else{"readwrite"},"length":4}))
}
fn lock(s: &mut State, n: u16, start: u64, end: u64) -> Json {
    s.call(1, &json!({"op":"lock","number":n,"start":start,"end":end}))
}
fn unlock(s: &mut State, n: u16, start: u64, end: u64) -> Json {
    s.call(1, &json!({"op":"unlock","number":n,"start":start,"end":end}))
}
fn read(s: &mut State, n: u16, pos: u64) -> Json {
    s.call(1, &json!({"op":"read","number":n,"position":pos}))
}
fn write(s: &mut State, n: u16, pos: u64, bytes: &[u8]) -> Json {
    s.call(1, &json!({"op":"write","number":n,"position":pos,"data":crate::io::base64_encode(bytes)}))
}
fn code(v: &Json, n: i32) {
    assert_eq!(v["error"]["number"], n, "{v}");
}
#[test]
fn binary_ranges_are_exact_owned_and_do_not_move_cursors_or_corrupt_refused_writes() {
    let p = path();
    let bytes = std::fs::read(&p).unwrap();
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    assert!(open(&mut s, &p, 2, "binary").is_null());
    assert!(lock(&mut s, 1, 3, 5).is_null());
    code(&lock(&mut s, 2, 5, 7), 70);
    code(&lock(&mut s, 1, 4, 4), 70);
    code(&unlock(&mut s, 2, 3, 5), 70);
    code(&unlock(&mut s, 1, 3, 4), 70);
    code(&unlock(&mut s, 1, 1, LIMIT), 70);
    assert_eq!(s.call(1, &json!({"op":"info","number":1}))["position"], 1);
    code(&read(&mut s, 2, 3), 70);
    let prefix = read(&mut s, 2, 1);
    assert_eq!(prefix["data"], "MDE=");
    assert_eq!(prefix["locked"], true);
    code(&write(&mut s, 2, 2, b"BLOCKED"), 70);
    // Windows locks also exclude an independent OS reader. Inspect through the owner.
    let unchanged = read(&mut s, 1, 1);
    assert!(unchanged["error"].is_null(), "{unchanged}");
    assert_eq!(unchanged["data"], crate::io::base64_encode(&bytes));
    assert_eq!(s.call(1, &json!({"op":"info","number":2}))["position"], 1);
    assert!(write(&mut s, 2, 6, b"Z").is_null());
    assert!(write(&mut s, 1, 3, b"OWN").is_null());
    assert!(unlock(&mut s, 1, 3, 5).is_null());
    assert!(lock(&mut s, 2, 3, 5).is_null());
    assert!(s.call(1, &json!({"op":"unlock","number":1})).is_null());
    code(&lock(&mut s, 1, 3, 5), 70);
    s.reset(1);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    assert!(lock(&mut s, 1, 3, 5).is_null());
    s.close(1);
    std::fs::remove_file(p).unwrap();
}
#[test]
fn random_record_locks_cover_inclusive_records_and_future_bytes() {
    let p = path();
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "random").is_null());
    assert!(open(&mut s, &p, 2, "binary").is_null());
    assert!(lock(&mut s, 1, 2, 3).is_null()); // bytes 5 through 12
    assert!(write(&mut s, 2, 4, b"X").is_null());
    code(&write(&mut s, 2, 5, b"X"), 70);
    code(&write(&mut s, 2, 12, b"X"), 70);
    assert!(write(&mut s, 2, 13, b"X").is_null());
    assert!(lock(&mut s, 1, 6, 6).is_null()); // beyond EOF, bytes 21 through 24
    code(&write(&mut s, 2, 21, b"X"), 70);
    assert!(s.call(1, &json!({"op":"close","number":1})).is_null());
    assert!(write(&mut s, 2, 21, b"X").is_null());
    assert_eq!(std::fs::metadata(&p).unwrap().len(), 21);
    s.close(1);
    std::fs::remove_file(p).unwrap();
}
#[test]
fn sequential_ranges_lock_the_entire_file_even_with_ignored_invalid_bounds() {
    for mode in ["input", "output", "append"] {
        let p = path();
        let mut a = configured(&p, true);
        assert!(open(&mut a, &p, 1, mode).is_null());
        assert!(lock(&mut a, 1, 0, u64::MAX).is_null());
        let mut b = configured(&p, true);
        if mode == "input" {
            assert!(open(&mut b, &p, 1, "binary").is_null());
            code(&write(&mut b, 1, 1, b"X"), 70);
        } else {
            // Sequential output already has an exclusive channel association.
            code(&open(&mut b, &p, 1, "binary"), 55);
        }
        assert!(unlock(&mut a, 1, 99, 99).is_null());
        if mode == "input" {
            assert!(write(&mut b, 1, 1, b"X").is_null());
        }
        a.close(1);
        b.close(1);
        std::fs::remove_file(p).unwrap();
    }
}
#[test]
fn invalid_ranges_readonly_whole_locks_and_cleanup_keep_authorization_scoped() {
    let p = path();
    let mut s = configured(&p, false);
    assert!(s.call(1, &json!({"op":"open","number":1,"path":p,"mode":"binary","access":"read"})).is_null());
    for (lo, hi) in [(0, 1), (3, 2), (1, LIMIT + 1), (i32::MAX as u64 + 1, i32::MAX as u64 + 1)] {
        code(&lock(&mut s, 1, lo, hi), 63);
    }
    code(&lock(&mut s, 2, 1, 2), 52);
    assert!(s.call(1, &json!({"op":"lock","number":1})).is_null());
    let mut b = configured(&p, true);
    assert!(open(&mut b, &p, 1, "binary").is_null());
    code(&read(&mut b, 1, 1), 70);
    assert!(s.call(1, &json!({"op":"unlock","number":1})).is_null());
    assert!(read(&mut b, 1, 1)["error"].is_null());
    assert!(lock(&mut s, 1, 1, 1).is_null());
    s.configure(1, &json!({"path":null})).unwrap();
    assert!(write(&mut b, 1, 1, b"X").is_null());
    b.close(1);
    std::fs::remove_file(p).unwrap();
}
fn child(p: &std::path::Path, operation: Json, expected: i32, exit: bool) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", &format!("{module}::range_child"), "--nocapture"])
        .env("GRIDCRAFT_RANGE48_TEST", json!({"path":p,"operation":operation,"expected":expected,"exit":exit}).to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains(if exit { "RANGE48_EXIT" } else { "1 passed" }));
}
#[test]
#[ignore = "invoked only by the range subprocess fixture"]
fn range_child() {
    let q: Json = serde_json::from_str(&std::env::var("GRIDCRAFT_RANGE48_TEST").unwrap()).unwrap();
    let p = PathBuf::from(q["path"].as_str().unwrap());
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    let result = s.call(1, &q["operation"]);
    if q["expected"] == 0 {
        assert!(result["error"].is_null(), "{result}");
    } else {
        assert_eq!(result["error"]["number"], q["expected"], "{result}");
    }
    if q["exit"] == true {
        println!("RANGE48_EXIT");
        std::io::stdout().flush().unwrap();
        std::process::exit(0);
    }
}
#[test]
fn real_processes_respect_ranges_and_os_leases_disappear_after_process_exit() {
    let p = path();
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    assert!(lock(&mut s, 1, 3, 5).is_null());
    child(&p, json!({"op":"lock","number":1,"start":5,"end":6}), 70, false);
    child(&p, json!({"op":"write","number":1,"position":3,"data":"WA=="}), 70, false);
    child(&p, json!({"op":"read","number":1,"position":4}), 70, false);
    child(&p, json!({"op":"write","number":1,"position":6,"data":"WA=="}), 0, false);
    child(&p, json!({"op":"lock","number":1,"start":6,"end":8}), 0, true);
    assert!(lock(&mut s, 1, 6, 8).is_null());
    s.reset(1);
    child(&p, json!({"op":"lock","number":1,"start":3,"end":8}), 0, false);
    s.close(1);
    std::fs::remove_file(p).unwrap();
}
#[test]
fn bounded_registry_reuses_slots_and_whole_unlock_releases_all_owned_ranges() {
    let p = path();
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    for n in 1..=128 {
        assert!(lock(&mut s, 1, n, n).is_null(), "{n}");
    }
    code(&lock(&mut s, 1, 129, 129), 67);
    assert!(unlock(&mut s, 1, 64, 64).is_null());
    assert!(lock(&mut s, 1, 129, 129).is_null());
    assert!(s.call(1, &json!({"op":"unlock","number":1})).is_null());
    assert!(lock(&mut s, 1, 1, LIMIT).is_null());
    s.close(1);
    std::fs::remove_file(p).unwrap();
}
#[cfg(windows)]
#[test]
fn native_windows_region_blocks_an_uncooperative_file_handle() {
    let p = path();
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    assert!(lock(&mut s, 1, 3, 5).is_null());
    let mut peer = configured(&p, true);
    assert!(open(&mut peer, &p, 1, "binary").is_null(), "a region lock must not prevent a compatible Open");
    assert!(write(&mut peer, 1, 1, b"P").is_null());
    code(&write(&mut peer, 1, 3, b"X"), 70);
    peer.close(1);
    let mut other = File::options().read(true).write(true).open(&p).unwrap();
    other.seek(SeekFrom::Start(2)).unwrap();
    assert!(other.write_all(b"X").is_err());
    other.seek(SeekFrom::Start(5)).unwrap();
    other.write_all(b"X").unwrap();
    assert!(unlock(&mut s, 1, 3, 5).is_null());
    other.seek(SeekFrom::Start(2)).unwrap();
    other.write_all(b"X").unwrap();
    drop(other);
    s.close(1);
    std::fs::remove_file(p).unwrap();
}

#[test]
fn input_fields_stop_at_locked_boundaries_without_disclosing_or_skipping_them() {
    let p = path();
    std::fs::write(&p, b"123,456,789,tail").unwrap();
    let mut s = configured(&p, true);
    assert!(open(&mut s, &p, 1, "binary").is_null());
    assert!(open(&mut s, &p, 2, "binary").is_null());
    assert!(lock(&mut s, 1, 5, 8).is_null());
    let field = s.call(1, &json!({"op":"field","number":2}));
    assert_eq!(field["data"], "MTIz");
    assert_eq!(field["consumed"], 4);
    assert!(s.call(1, &json!({"op":"advanceField","number":2,"count":4})).is_null());
    code(&s.call(1, &json!({"op":"field","number":2})), 70);
    assert!(unlock(&mut s, 1, 5, 8).is_null());
    assert!(lock(&mut s, 1, 7, 7).is_null());
    code(&s.call(1, &json!({"op":"field","number":2})), 70);
    assert_eq!(s.call(1, &json!({"op":"info","number":2}))["position"], 5);
    s.close(1);
    std::fs::remove_file(p).unwrap();
}

#[test]
fn sharing_handover_waits_for_a_closing_request_clone() {
    let p = path();
    let mut s = configured(&p, true);
    assert!(s.call(1, &json!({"op":"open","number":1,"path":p,"mode":"binary","lock":"lockreadwrite"})).is_null());
    let held = s.docs.get(&1).unwrap().channels.get(&1).unwrap().clone();
    s.reset(1);
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        drop(held);
    });
    assert!(open(&mut s, &p, 1, "binary").is_null());
    release.join().unwrap();
    s.close(1);
    std::fs::remove_file(p).unwrap();
}
