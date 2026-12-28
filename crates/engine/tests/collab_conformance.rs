//! Protocol 2 conformance: replays craft-collab's GridCraft schema-1 transcripts
//! (`conformance/gridcraft-1-*.jsonl`, format in craft-collab's `docs/conformance.md`) against the
//! engine. The test stands in for the transport `org.craft.conformance`: `run` lines are engine
//! commands, `in` lines go to the session's collab inbox, `out` lines are matched against what
//! the session sent, `model` lines against the workbook, `notice` lines against the status-bar
//! messages, and `decodesTo` against what another peer would build from every update so far.
//! The chat transcripts (`gridcraft-1-chat*`, craft-collab `docs/chat.md`) add `chat` lines (the
//! workbook's chat, a pattern), `typing` lines (who the room shows typing), `chatDecodesTo` (the
//! chat another peer would read), `fails` on `run` lines (the command must be refused) and
//! variables bound by patterns (`"$mine1"`) used in later `run` params.
//!
//! The transcripts live in the craft-collab repository: `CRAFT_COLLAB_DIR`, or a checkout next
//! to this one (`../craft-collab`). Without one the test says so and passes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gridcraft_engine::collab_core::crypto::{self, Key};
use gridcraft_engine::collab_core::{Replica, b64_decode, input};
use gridcraft_engine::model::Workbook;
use gridcraft_engine::plugin::push::{Incoming, Pushed};
use gridcraft_engine::{Session, collab};
use serde_json::{Value as Json, json};
use sha2::Digest;

const TRANSPORT: &str = "org.craft.conformance";
/// The craft-collab revision these transcripts were taken from.
const CORPUS_REV: &str = "f42608e598f2274055adcfdab43b4d660a3b7438";
/// SHA-256 of each `gridcraft-1-*.jsonl` transcript at [`CORPUS_REV`].
const CORPUS_SHA256: &[(&str, &str)] = &[
    ("gridcraft-1-chat-share.jsonl", "33470bc5d98c57376ee83fb56cb14c74af126ad43482999ee90eb7b0b05d21ea"),
    ("gridcraft-1-chat.jsonl", "1d97c5a22e49709c0a730a9f4a7bcff274ec2f55b3643e0777e4fc4977496072"),
    ("gridcraft-1-encrypted.jsonl", "e3eb1b199b36603a5d999e8010f4505956c9c1f7ae4c9025615182fc8ecef470"),
    ("gridcraft-1-join.jsonl", "32dd7836a226a2fa5aff32bb8e45a784e9409e833c701c59af6af0bcbc4e64f7"),
    ("gridcraft-1-offline.jsonl", "4f0a808ca10cc41c1f2d47777856ab2322fb3264785af735af9d973cff21bbb4"),
    ("gridcraft-1-robustness.jsonl", "11cc177fea96db23fce92d76a5afd3c396990402b85ca7463d3388213bdcde22"),
    ("gridcraft-1-share.jsonl", "a7ad3f81d56ba77cdd7bd83637d2b37e0bf3d403ec2477c80e4895ab95b2fd59"),
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The pinned corpus: same revision when its checkout has `.git`, and pinned file hashes
/// always. An exported corpus without `.git` is judged by its transcript hashes alone.
fn verify_corpus(dir: &Path, files: &[PathBuf]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for file in files {
        let name = file.file_name().and_then(|n| n.to_str()).ok_or("a conformance transcript has no name")?;
        let want =
            CORPUS_SHA256.iter().find(|(n, _)| *n == name).map(|(_, h)| *h).ok_or_else(|| format!("unpinned conformance transcript {name}"))?;
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let got = hex(&sha2::Sha256::digest(&bytes));
        if got != want {
            return Err(format!("{}: SHA-256 {got}, pinned {want} (corpus {CORPUS_REV})", file.display()));
        }
        seen.insert(name.to_string());
    }
    for (name, _) in CORPUS_SHA256 {
        if !seen.contains(*name) {
            return Err(format!("the pinned conformance transcript {name} is missing"));
        }
    }
    let repo = dir.parent().unwrap_or(dir);
    if repo.join(".git").exists() {
        let out = std::process::Command::new("git").arg("-C").arg(repo).args(["rev-parse", "HEAD"]).output();
        let rev = out.ok().filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok()).map(|s| s.trim().to_string());
        if rev.as_deref() != Some(CORPUS_REV) {
            return Err(format!("craft-collab is at {}, pinned {CORPUS_REV}", rev.unwrap_or_else(|| "an unknown revision".into())));
        }
    }
    Ok(())
}

fn transcripts() -> Result<Option<Vec<PathBuf>>, String> {
    let explicit = std::env::var_os("CRAFT_COLLAB_DIR").is_some();
    let dir = std::env::var_os("CRAFT_COLLAB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../craft-collab"))
        .join("conformance");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        // No sibling checkout: the transcripts aren't here, so the test skips like an empty one.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !explicit => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("gridcraft-1-") && n.ends_with(".jsonl")))
        .collect();
    files.sort();
    if explicit && files.is_empty() {
        return Err(format!("CRAFT_COLLAB_DIR selected {} but it has no conformance transcripts", dir.display()));
    }
    if files.is_empty() {
        return Ok(None);
    }
    verify_corpus(&dir, &files)?;
    Ok(Some(files))
}

/// Pattern matching of `out` and `chat` lines: `$any`, `$b64`, `$int`, `$absent`, and any other
/// `$name` (`$clientId`, `$mine1`) bound the first time and equal afterwards.
fn matches(pat: &Json, v: Option<&Json>, vars: &mut BTreeMap<String, Json>) -> bool {
    match pat {
        Json::String(p) if p == "$absent" => v.is_none(),
        Json::String(p) if p == "$any" => v.is_some(),
        Json::String(p) if p == "$b64" => v.and_then(Json::as_str).is_some_and(|s| b64_decode(s).is_ok()),
        Json::String(p) if p == "$int" => v.is_some_and(|v| v.is_i64() || v.is_u64()),
        Json::String(p) if p.starts_with('$') => match (vars.get(p), v) {
            (Some(bound), Some(v)) => bound == v,
            (None, Some(v)) => {
                vars.insert(p.clone(), v.clone());
                true
            }
            _ => false,
        },
        Json::Object(o) => {
            let Some(Json::Object(vo)) = v else { return false };
            o.iter().all(|(k, p)| matches(p, vo.get(k), vars))
        }
        Json::Array(a) => {
            let Some(Json::Array(va)) = v else { return false };
            a.len() == va.len() && a.iter().zip(va).all(|(p, x)| matches(p, Some(x), vars))
        }
        other => v == Some(other),
    }
}

/// `run` params with the bound variables they name replaced.
fn substitute(p: &Json, vars: &BTreeMap<String, Json>) -> Json {
    match p {
        Json::String(s) if s.starts_with('$') => vars.get(s).cloned().unwrap_or_else(|| p.clone()),
        Json::Array(a) => Json::Array(a.iter().map(|x| substitute(x, vars)).collect()),
        Json::Object(o) => Json::Object(o.iter().map(|(k, x)| (k.clone(), substitute(x, vars))).collect()),
        _ => p.clone(),
    }
}

/// The chat another peer reads from `updates`.
fn decoded_chat(updates: &[Vec<u8>]) -> Result<Json, String> {
    let mut r = Replica::new(78);
    for u in updates {
        r.apply_update(u).map_err(|e| format!("a peer rejected a chat update: {e}"))?;
    }
    Ok(r.chat().to_json())
}

fn extra(msg: &Json) -> bool {
    matches!(msg.get("method").and_then(Json::as_str), Some("collab/awareness" | "collab/sync1" | "host/log"))
}

/// A workbook as the transcripts describe it.
fn model_of(title: &str, wb: Option<&Workbook>) -> Json {
    let sheets: Vec<Json> = wb
        .map(|wb| {
            wb.sheets
                .iter()
                .map(|sh| {
                    let cells: BTreeMap<String, String> =
                        sh.cells.iter().map(|(pos, c)| (pos.a1(), input::encode(c))).filter(|(_, i)| !i.is_empty()).collect();
                    json!({"name": sh.name, "cells": cells})
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"title": title, "sheets": sheets})
}

/// What another peer builds from `updates` (already decrypted).
fn decoded(updates: &[Vec<u8>]) -> Result<Json, String> {
    let mut r = Replica::new(77);
    for u in updates {
        r.apply_update(u).map_err(|e| format!("a peer rejected an update: {e}"))?;
    }
    match r.refresh(&Arc::new(Workbook::new())) {
        Ok(Some(out)) => Ok(model_of(&r.title().unwrap_or_default(), Some(&out.wb))),
        Ok(None) => Ok(model_of(&r.title().unwrap_or_default(), None)),
        Err(e) => Err(format!("a peer couldn't read the update: {e}")),
    }
}

struct Replay {
    s: Session,
    now: u64,
    pending: Vec<Json>,
    notices: Vec<String>,
    vars: BTreeMap<String, Json>,
    /// Updates a peer would have: valid `in` ones and the app's own, decrypted.
    updates: Vec<Vec<u8>>,
    key: Option<Key>,
    room: String,
    title: String,
}

impl Replay {
    fn open(&self, method: &str, text: &str) -> Option<Vec<u8>> {
        let data = b64_decode(text).ok()?;
        match &self.key {
            Some(k) => crypto::decrypt(k, &self.room, method, &data).ok(),
            None => Some(data),
        }
    }
    fn collect(&mut self) {
        for m in self.s.collab_take_outgoing() {
            let method = m.get("method").and_then(Json::as_str).unwrap_or("").to_string();
            let p = &m["params"];
            if method == "collab/update" || method == "collab/sync2" {
                if let Some(u) = p.get("update").and_then(Json::as_str).and_then(|t| self.open(&method, t)) {
                    self.updates.push(u);
                }
            } else if method.is_empty()
                && let Some(u) = m.get("result").and_then(|r| r.get("update")).and_then(Json::as_str).and_then(|t| self.open("collab/snapshot", t))
            {
                self.updates.push(u);
            }
            self.pending.push(m);
        }
        self.notices.extend(self.s.collab_take_notices());
        if let Some(t) = self.s.active_room().and_then(|r| r.title()) {
            self.title = t;
        }
    }
    fn model(&self) -> Json {
        if collab::read_only(&self.s).as_deref() == Some("Joining…") {
            return model_of(&self.title, None);
        }
        model_of(&self.title, self.s.doc().ok().map(|d| &*d.wb))
    }
}

fn replay(path: &PathBuf) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut r = Replay {
        s: Session::new(),
        now: 1_000,
        pending: vec![],
        notices: vec![],
        vars: BTreeMap::new(),
        updates: vec![],
        key: None,
        room: String::new(),
        title: String::new(),
    };
    r.s.new_workbook();
    r.s.collab_serve_in_memory(TRANSPORT);
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        let l: Json = serde_json::from_str(line).map_err(|e| format!("line {n}: {e}"))?;
        match l["t"].as_str().unwrap_or("") {
            "run" => {
                let cmd = l["command"].as_str().unwrap_or("");
                let params = substitute(&l["params"], &r.vars);
                if cmd == "collab.join" {
                    r.room = params["room"].as_str().unwrap_or("").to_string();
                    r.key = params.get("key").and_then(Json::as_str).and_then(|k| Key::from_base64(k).ok());
                }
                if l.get("fails").and_then(Json::as_bool) == Some(true) {
                    if r.s.execute(cmd, params.clone()).is_ok() {
                        return Err(format!("line {n}: {cmd} {params} should have been refused"));
                    }
                } else {
                    r.s.execute(cmd, params).map_err(|e| format!("line {n}: {cmd}: {e}"))?;
                }
                r.collect();
            }
            "in" => {
                let msg = l["msg"].clone();
                let valid = l.get("valid").and_then(Json::as_bool) != Some(false);
                let method = msg.get("method").and_then(Json::as_str).unwrap_or("").to_string();
                let p = msg.get("params").cloned().unwrap_or(Json::Null);
                if valid && (method == "collab/update" || method == "collab/sync2") && p.get("room").and_then(Json::as_str) == Some(r.room.as_str()) {
                    let sealed = if p.get("snapshot").and_then(Json::as_bool) == Some(true) { "collab/snapshot" } else { method.as_str() };
                    if let Some(u) = p.get("update").and_then(Json::as_str).and_then(|t| r.open(sealed, t)) {
                        r.updates.push(u);
                    }
                }
                r.now += 10;
                r.s.collab_poll_pushed(r.now, vec![Pushed { plugin: TRANSPORT.into(), incoming: Incoming::Message(msg), generation: 0 }]);
                r.collect();
            }
            "out" => {
                let pat = &l["msg"];
                let optional = l.get("optional").and_then(Json::as_bool) == Some(true);
                let mut i = 0;
                let mut found = None;
                while i < r.pending.len() {
                    let mut vars = r.vars.clone();
                    if matches(pat, r.pending.get(i), &mut vars) {
                        r.vars = vars;
                        found = Some(i);
                        break;
                    }
                    if !extra(&r.pending[i]) {
                        break;
                    }
                    i += 1;
                }
                match found {
                    Some(i) => {
                        r.pending.drain(..=i);
                        if let Some(want) = l.get("chatDecodesTo") {
                            let got = decoded_chat(&r.updates)?;
                            if !matches(want, Some(&got), &mut r.vars) {
                                return Err(format!("line {n}: the chat decodes to\n{got}\nnot\n{want}"));
                            }
                        }
                        if let Some(want) = l.get("decodesTo") {
                            let got = decoded(&r.updates)?;
                            if &got != want {
                                return Err(format!("line {n}: decodes to\n{got}\nnot\n{want}"));
                            }
                        }
                    }
                    None if optional => {}
                    None => return Err(format!("line {n}: expected {pat}\n sent: {:?}", r.pending)),
                }
            }
            "quiet" => {
                if let Some(m) = r.pending.iter().find(|m| !extra(m)) {
                    return Err(format!("line {n}: expected quiet, sent {m}"));
                }
                r.pending.clear();
            }
            "model" => {
                let got = r.model();
                if got != l["model"] {
                    return Err(format!("line {n}: model\n{got}\nnot\n{}", l["model"]));
                }
            }
            "chat" => {
                let got = r.s.doc().map(|d| d.wb.chat.to_json()).unwrap_or(Json::Null);
                if !matches(&l["chat"], Some(&got), &mut r.vars) {
                    return Err(format!("line {n}: chat\n{got}\nnot\n{}", l["chat"]));
                }
            }
            "typing" => {
                let mut want: Vec<String> =
                    l["names"].as_array().map(|a| a.iter().filter_map(Json::as_str).map(str::to_string).collect()).unwrap_or_default();
                want.sort();
                let got = r.s.active_room().map(|room| room.typing_names()).unwrap_or_default();
                if got != want {
                    return Err(format!("line {n}: typing {got:?}, not {want:?}"));
                }
            }
            "notice" => {
                let want = l["contains"].as_str().unwrap_or("");
                if !r.notices.iter().any(|t| t.contains(want)) {
                    return Err(format!("line {n}: no notice containing {want:?} (got {:?})", r.notices));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[test]
fn craft_collab_transcripts() {
    let files = match transcripts() {
        Ok(Some(files)) => files,
        Ok(None) => {
            eprintln!("craft-collab's conformance transcripts aren't here (set CRAFT_COLLAB_DIR): skipped");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let mut failures = Vec::new();
    for f in &files {
        if let Err(e) = replay(f) {
            failures.push(format!("{}: {e}", f.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
