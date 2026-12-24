use super::*;
const SOURCE: &str =
    "Sub Main()\nDim n As Long\nn=3\nRange(\"A1\").Value=n\nCall Add(n)\nRange(\"A2\").Value=n\nEnd Sub\nSub Add(ByRef n As Long)\nn=n+4\nEnd Sub";
fn prepared() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Module1","source":SOURCE})).unwrap();
    s
}
fn paused(s: &mut Session) -> Json {
    for _ in 0..5000 {
        let p = s.execute("vba.poll", json!({})).unwrap();
        if p["paused"] == true {
            return s.execute("vba.debugState", json!({})).unwrap();
        }
        assert_ne!(p["running"], false, "{p}");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("debug pause timed out")
}
fn cell(s: &Session, at: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(at).unwrap())
}
fn debugger_breakpoints_steps_live_cells_undo_and_cancel() {
    let mut s = prepared();
    assert!(s.execute("vba.debug", json!({"action":"start","name":"Module1.Main","breakpoints":[{"module":"Module1","line":8}]})).is_err());
    assert!(!s.vba.busy());
    s.execute("vba.debug", json!({"action":"start","name":"Module1.Main","stopOnEntry":false,"breakpoints":[{"module":"module1","line":6}]}))
        .unwrap();
    let p = paused(&mut s);
    assert_eq!(p["snapshot"]["frames"][0]["line"], 6);
    assert_eq!(cell(&s, "A1"), Value::Number(3.));
    assert_eq!(cell(&s, "A2"), Value::Empty);
    assert!(s.execute("cell.set", json!({"cell":"Z1","input":"bad"})).is_err());
    assert!(s.execute("file.save", json!({})).is_err());
    assert!(s.execute("vba.debug", json!({"action":"runTo","module":"Module1","line":8})).is_err());
    assert_eq!(s.execute("vba.debugState", json!({})).unwrap()["paused"], true);
    s.execute("vba.debug", json!({"action":"step","breakpoints":[]})).unwrap();
    let p = paused(&mut s);
    assert_eq!(p["snapshot"]["frames"].as_array().unwrap().len(), 2);
    assert_eq!(p["snapshot"]["frames"][0]["line"], 10);
    s.execute("vba.debug", json!({"action":"out"})).unwrap();
    let p = paused(&mut s);
    assert_eq!(p["snapshot"]["frames"][0]["locals"][0]["value"], "7");
    assert_eq!(cell(&s, "A2"), Value::Empty);
    s.execute("vba.debug", json!({"action":"continue"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(cell(&s, "A2"), Value::Number(7.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Empty);
    assert_eq!(cell(&s, "A2"), Value::Empty);
    s.execute("vba.debug", json!({"action":"start","name":"Module1.Main","stopOnEntry":false,"breakpoints":[{"module":"Module1","line":7}]}))
        .unwrap();
    paused(&mut s);
    assert_eq!(cell(&s, "A1"), Value::Number(3.));
    s.execute("vba.cancel", json!({})).unwrap();
    assert!(!s.vba.busy());
    assert_eq!(cell(&s, "A1"), Value::Empty);
}
fn debugger_run_to_cursor_and_runtime_failure_rollback() {
    let mut s = prepared();
    s.execute("vba.debug", json!({"action":"start","name":"Module1.Main"})).unwrap();
    paused(&mut s);
    s.execute("vba.debug", json!({"action":"runTo","module":"Module1","line":7})).unwrap();
    assert_eq!(paused(&mut s)["snapshot"]["frames"][0]["line"], 7);
    s.execute("vba.cancel", json!({})).unwrap();
    s.execute("vba.saveModule", json!({"name":"Broken","source":"Sub Main()\nRange(\"A1\").Value=8\nErr.Raise 11\nEnd Sub"})).unwrap();
    s.execute(
        "vba.debug",
        json!({"action":"start","name":"Broken.Main","breakOnError":"none","stopOnEntry":false,"breakpoints":[{"module":"Broken","line":4}]}),
    )
    .unwrap();
    paused(&mut s);
    assert_eq!(cell(&s, "A1"), Value::Number(8.));
    s.execute("vba.debug", json!({"action":"continue"})).unwrap();
    let done = pump_vba(&mut s, false);
    assert!(done["error"].as_str().unwrap().contains("11"));
    assert_eq!(cell(&s, "A1"), Value::Empty);
}

fn debugger_immediate_watches_conditions_logs_and_undo() {
    let mut s = prepared();
    assert!(
        s.execute(
            "vba.debug",
            json!({"action":"start","name":"Module1.Main","stopOnEntry":false,"breakpoints":[{"module":"Module1","line":6,"condition":"n >"}]})
        )
        .is_err()
    );
    assert!(!s.vba.busy());
    s.execute("vba.debug",json!({"action":"start","name":"Module1.Main","stopOnEntry":false,"breakpoints":[{"module":"Module1","line":6,"condition":"n=3"}],"watches":["n*2","Range(\"A1\").Value"]})).unwrap();
    let p = paused(&mut s);
    assert_eq!(p["snapshot"]["watches"][0]["result"]["value"], "6");
    assert!(p["snapshot"]["watches"][1]["error"].is_string());
    for source in ["? Range(\"A1\").Value", "n=10", "Call Add(n)", "Debug.Print n", "Range(\"B1\").Value=99", "n=1/0"] {
        s.execute("vba.debug", json!({"action":"immediate","source":source})).unwrap();
        assert_eq!(paused(&mut s)["snapshot"]["frames"][0]["line"], 6);
    }
    let p = s.execute("vba.debugState", json!({})).unwrap();
    assert_eq!(p["snapshot"]["watches"][0]["result"]["value"], "28");
    assert_eq!(p["console"][0], "14");
    assert_eq!(cell(&s, "B1"), Value::Number(99.));
    assert_eq!(p["immediate"][0]["result"]["result"]["value"], "3");
    assert_eq!(p["immediate"][5]["result"]["ok"], false);
    assert!(s.execute("vba.debug", json!({"action":"inspect","frame":999})).is_err());
    assert!(s.execute("vba.debug", json!({"action":"inspect","watches":vec!["n";65]})).is_err());
    assert_eq!(s.execute("vba.debugState", json!({})).unwrap()["paused"], true);
    s.execute("vba.debug", json!({"action":"continue","breakpoints":[]})).unwrap();
    finish_vba(&mut s);
    assert_eq!(cell(&s, "A2"), Value::Number(18.));
    assert_eq!(s.execute("vba.debugState", json!({})).unwrap()["console"][0], "14");
    s.execute("edit.undo", json!({})).unwrap();
    for cell_name in ["A1", "A2", "B1"] {
        assert_eq!(cell(&s, cell_name), Value::Empty);
    }
}

fn debugger_pause_cpu_loop_inspect_change_resume_and_cancel() {
    let mut s = prepared();
    s.execute(
        "vba.saveModule",
        json!({"name":"CPU","source":"Sub Main()\nDim done As Boolean\nDo While Not done\nLoop\nRange(\"A1\").Value=42\nEnd Sub"}),
    )
    .unwrap();
    for cancel in [false, true] {
        s.execute("vba.debug", json!({"action":"start","name":"CPU.Main","stopOnEntry":false})).unwrap();
        s.execute("vba.debug", json!({"action":"pause"})).unwrap();
        let p = paused(&mut s);
        assert_eq!(p["snapshot"]["reason"], "pause-request");
        assert_eq!(p["snapshot"]["setNextLines"], json!([]));
        if cancel {
            s.execute("vba.cancel", json!({})).unwrap();
            assert_eq!(cell(&s, "A1"), Value::Empty);
            break;
        }
        s.execute("vba.debug", json!({"action":"immediate","source":"done=True"})).unwrap();
        paused(&mut s);
        s.execute("vba.debug", json!({"action":"continue"})).unwrap();
        finish_vba(&mut s);
        assert_eq!(cell(&s, "A1"), Value::Number(42.));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(cell(&s, "A1"), Value::Empty);
    }
}
fn debugger_fault_frame_live_repair_retry_and_original_error_rollback() {
    let mut s = prepared();
    s.execute("vba.saveModule",json!({"name":"Fault","source":"Sub Main()\nDim n As Long\nCall Divide(n)\nRange(\"A2\").Value=n\nEnd Sub\nSub Divide(ByRef n As Long)\nDim answer As Double\nanswer=12/n\nRange(\"A1\").Value=answer\nEnd Sub"})).unwrap();
    s.execute("vba.debug", json!({"action":"start","name":"Fault.Main","stopOnEntry":false})).unwrap();
    let p = paused(&mut s);
    assert_eq!(p["snapshot"]["fault"]["number"], 11);
    assert_eq!(p["snapshot"]["frames"].as_array().unwrap().len(), 2);
    assert_eq!(p["snapshot"]["frames"][0]["line"], 9);
    assert!(s.execute("vba.debug", json!({"action":"setNext","module":"Fault","line":9,"frame":0})).is_err());
    assert_eq!(s.execute("vba.debugState", json!({})).unwrap()["paused"], true);
    s.execute("vba.debug", json!({"action":"immediate","source":"n=3"})).unwrap();
    paused(&mut s);
    s.execute("vba.debug", json!({"action":"retry"})).unwrap();
    finish_vba(&mut s);
    assert_eq!(cell(&s, "A1"), Value::Number(4.));
    assert_eq!(cell(&s, "A2"), Value::Number(3.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Empty);
    s.execute("vba.debug", json!({"action":"start","name":"Fault.Main","stopOnEntry":false})).unwrap();
    paused(&mut s);
    s.execute("vba.debug", json!({"action":"continue"})).unwrap();
    let done = pump_vba(&mut s, false);
    assert!(done["error"].as_str().unwrap().contains("11"));
    assert_eq!(cell(&s, "A1"), Value::Empty);
}
fn debugger_set_next_is_atomic_and_stays_paused_before_target_execution() {
    let mut s = prepared();
    s.execute(
        "vba.saveModule",
        json!({"name":"Jump","source":"Sub Main()\nDim n As Long\nn=1\nIf True Then\nn=99\nEnd If\nn=7\nRange(\"A1\").Value=n\nEnd Sub"}),
    )
    .unwrap();
    s.execute("vba.debug", json!({"action":"start","name":"Jump.Main","stopOnEntry":false,"breakpoints":[{"module":"Jump","line":5}]})).unwrap();
    s.execute("vba.debug", json!({"action":"pause"})).unwrap();
    let p = paused(&mut s);
    let sequence = p["snapshot"]["sequence"].clone();
    assert_eq!(p["pauseRequested"], false);
    for target in
        [json!({"action":"setNext","module":"Jump","line":6}), json!({"action":"setNext","module":"Module1","line":3}), json!({"action":"retry"})]
    {
        assert!(s.execute("vba.debug", target).is_err());
        assert_eq!(s.execute("vba.debugState", json!({})).unwrap()["snapshot"]["sequence"], sequence);
    }
    s.execute("vba.debug", json!({"action":"setNext","module":"Jump","line":8})).unwrap();
    let p = paused(&mut s);
    assert_eq!(p["snapshot"]["frames"][0]["line"], 8);
    assert_eq!(p["snapshot"]["frames"][0]["locals"][0]["value"], "1");
    assert_eq!(cell(&s, "A1"), Value::Empty);
    s.execute("vba.debug", json!({"action":"continue","breakpoints":[]})).unwrap();
    finish_vba(&mut s);
    assert_eq!(cell(&s, "A1"), Value::Number(7.));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(cell(&s, "A1"), Value::Empty);
}

fn editor_symbols_are_read_only_and_debugger_expands_stored_values() {
    let mut s = prepared();
    s.execute("vba.saveModule",json!({"name":"Inspect","source":"Public Type Data\nAmount As Long\nEnd Type\nSub Main()\nDim r As Data\nr.Amount=9\nDim a(1 To 2) As Long\na(1)=7\nStop\nRange(\"Z1\").Value=99\nEnd Sub"})).unwrap();
    s.execute("vba.enable", json!({"enabled":false})).unwrap();
    let inventory = s.execute("vba.modules", json!({})).unwrap();
    let m = inventory["modules"].as_array().unwrap().iter().find(|m| m["name"] == "Inspect").unwrap();
    assert_eq!(m["symbolsVersion"], 1);
    assert!(m["symbols"].as_array().unwrap().iter().any(|v| v["name"] == "Amount" && v["scope"] == "Data"));
    assert_eq!(cell(&s, "Z1"), Value::Empty);
    assert_eq!(s.execute("vba.status", json!({})).unwrap()["enabled"], false);
    s.execute("vba.enable", json!({"enabled":true})).unwrap();
    s.execute("vba.debug", json!({"action":"start","name":"Inspect.Main","stopOnEntry":false,"previewDepth":2})).unwrap();
    let p = paused(&mut s);
    let locals = p["snapshot"]["frames"][0]["locals"].as_array().unwrap();
    assert_eq!(locals.iter().find(|v| v["name"] == "r").unwrap()["children"][0]["value"], "9");
    assert_eq!(locals.iter().find(|v| v["name"] == "a").unwrap()["children"][0]["value"], "7");
    assert!(s.execute("vba.debug", json!({"action":"inspect","previewDepth":5})).is_err());
    assert_eq!(s.execute("vba.debugState", json!({})).unwrap()["paused"], true);
    s.execute("vba.cancel", json!({})).unwrap();
    assert_eq!(cell(&s, "Z1"), Value::Empty);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        debugger_breakpoints_steps_live_cells_undo_and_cancel => [],
        debugger_run_to_cursor_and_runtime_failure_rollback => [],
        debugger_immediate_watches_conditions_logs_and_undo => [],
        debugger_pause_cpu_loop_inspect_change_resume_and_cancel => [],
        debugger_fault_frame_live_repair_retry_and_original_error_rollback => [],
        debugger_set_next_is_atomic_and_stays_paused_before_target_execution => [],
        editor_symbols_are_read_only_and_debugger_expands_stored_values => [],
    );
}
