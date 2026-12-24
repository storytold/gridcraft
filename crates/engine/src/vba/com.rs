//! Document-scoped permissions and logical handles for the isolated Windows COM broker.
use gridcraft_vba_bridge::{
    automation::{Error, Frame, OBJECTS, Result, canonical_file, file_paths, progids, scalar},
    automation_process::Client,
};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
#[derive(Default)]
struct Doc {
    allowed: BTreeSet<String>,
    files: BTreeSet<String>,
    client: Option<Client>,
    platform: Option<String>,
    handles: BTreeMap<u64, u64>,
}
#[derive(Default)]
pub struct State {
    pub executable: Option<PathBuf>,
    docs: BTreeMap<u64, Doc>,
    next: u64,
}
impl State {
    pub fn configure(&mut self, doc: u64, p: &Json) -> Result<Json> {
        let allowed = progids(p.get("progIds").unwrap_or(p))?;
        let files = file_paths(p.get("files"))?;
        if !allowed.is_empty() && !cfg!(windows) && self.executable.is_none() && std::env::var_os("GRIDCRAFT_COM_EXECUTABLE").is_none() {
            return Err(Error::new(429, "Native COM requires Windows and the matching gridcraft-com-broker"));
        }
        self.docs.insert(doc, Doc { allowed, files, ..Default::default() });
        Ok(self.status(doc))
    }
    pub fn reset(&mut self, doc: u64) {
        if let Some(d) = self.docs.get_mut(&doc) {
            d.client = None;
            d.handles.clear();
            d.platform = None;
        }
    }
    pub fn close(&mut self, doc: u64) {
        self.docs.remove(&doc);
    }
    pub fn authorized(&self, doc: u64, name: &str) -> bool {
        self.docs.get(&doc).is_some_and(|d| d.allowed.contains(&name.to_ascii_lowercase()))
    }
    pub fn status(&self, doc: u64) -> Json {
        let d = self.docs.get(&doc);
        json!({"enabled":d.is_some_and(|d|!d.allowed.is_empty()),"progIds":d.map(|d|d.allowed.iter().collect::<Vec<_>>()).unwrap_or_default(),"files":d.map(|d|d.files.iter().collect::<Vec<_>>()).unwrap_or_default(),"platform":d.and_then(|d|d.platform.as_deref()),"objects":d.map(|d|d.handles.len()).unwrap_or(0),"windows":cfg!(windows)})
    }
    pub fn collect(&mut self, doc: u64, state: &Json) {
        let Some(d) = self.docs.get_mut(&doc) else { return };
        let mut ids = BTreeSet::new();
        let mut stack = vec![(state, 0usize)];
        let mut count = 0usize;
        while let Some((v, depth)) = stack.pop() {
            count += 1;
            if count > 100_000 || depth > 64 {
                return;
            }
            match v {
                Json::Array(a) => {
                    if a.first().and_then(Json::as_str) == Some("com")
                        && let Some(id) = a.get(1).and_then(Json::as_u64)
                    {
                        ids.insert(id);
                    }
                    for v in a {
                        stack.push((v, depth + 1));
                    }
                }
                Json::Object(o) => {
                    for v in o.values() {
                        stack.push((v, depth + 1));
                    }
                }
                _ => {}
            }
        }
        d.handles.retain(|id, _| ids.contains(id));
        if let Some(client) = d.client.as_mut() {
            let remote = d.handles.values().copied().collect::<BTreeSet<_>>();
            if client.request(json!({"op":"retain","objects":remote})).is_err() {
                d.client = None;
                d.handles.clear();
                d.platform = None;
            }
        }
    }
    pub fn call(&mut self, doc: u64, p: &Json) -> Json {
        match self.request(doc, p) {
            Ok(value) => json!({"value":value}),
            Err(e) => json!({"error":{"number":e.number,"message":e.message}}),
        }
    }
    fn request(&mut self, doc: u64, p: &Json) -> Result<Json> {
        let mut frame = Frame(Vec::new());
        serde_json::to_writer(&mut frame, p).map_err(|_| Error::new(7, "COM request exceeds 1 MiB"))?;
        drop(frame);
        let executable = self.executable.clone().or_else(|| std::env::var_os("GRIDCRAFT_COM_EXECUTABLE").map(Into::into)).unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join(format!("gridcraft-com-broker{}", std::env::consts::EXE_SUFFIX))))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| "gridcraft-com-broker".into())
        });
        let d = self
            .docs
            .get_mut(&doc)
            .filter(|d| !d.allowed.is_empty())
            .ok_or_else(|| Error::new(70, "Authorize explicit COM ProgIDs in the application first"))?;
        let op = p.get("op").and_then(Json::as_str).unwrap_or("");
        let packet = if op == "bind" {
            let path = canonical_file(p.get("path").and_then(Json::as_str).ok_or_else(|| Error::new(52, "COM file path required"))?)?;
            if !d.files.contains(&path) {
                return Err(Error::new(70, "COM file is not authorized for this document"));
            }
            let name = match p.get("progid") {
                None | Some(Json::Null) => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .filter(|n| d.allowed.contains(&n.to_ascii_lowercase()))
                        .ok_or_else(|| Error::new(70, "COM ProgID is not authorized for this document"))?,
                ),
            };
            json!({"op":"bind","path":path,"progid":name})
        } else if op == "create" || op == "attach" {
            let name = p.get("progid").and_then(Json::as_str).ok_or_else(|| Error::new(5, "COM ProgID required"))?;
            if !d.allowed.contains(&name.to_ascii_lowercase()) {
                return Err(Error::new(70, "COM ProgID is not authorized for this document"));
            }
            if d.handles.len() >= OBJECTS {
                return Err(Error::new(7, "COM object limit reached"));
            }
            json!({"op":op,"progid":name})
        } else if op == "member" || op == "set" {
            let id = p.get("object").and_then(|v| v.get("com")).and_then(Json::as_u64).ok_or_else(|| Error::new(91, "COM object required"))?;
            let remote = d.handles.get(&id).ok_or_else(|| Error::new(91, "COM reference expired or belongs to another document"))?;
            let member = p
                .get("member")
                .and_then(Json::as_str)
                .filter(|s| s.len() <= 128 && !s.contains('\0'))
                .ok_or_else(|| Error::new(5, "Invalid COM member"))?;
            let args = match p.get("args") {
                None => &[][..],
                Some(Json::Array(a)) if a.len() <= 32 => a.as_slice(),
                _ => return Err(Error::new(450, "COM requires an array of at most 32 arguments")),
            };
            let args = args.iter().map(|v| d.encode(v)).collect::<Result<Vec<_>>>()?;
            let mut packet = json!({"op":"invoke","object":remote,"member":member,"args":args});
            if op == "member"
                && let Some(kind) = p.get("invokeKind")
            {
                let kind = kind.as_str().filter(|k| matches!(*k, "method" | "get")).ok_or_else(|| Error::new(5, "Invalid COM call type"))?;
                packet["invokeKind"] = json!(kind);
            }
            if op == "set" {
                packet["value"] = d.encode(p.get("value").ok_or_else(|| Error::new(449, "COM value required"))?)?;
                let kind = p
                    .get("invokeKind")
                    .map(|k| k.as_str().filter(|k| matches!(*k, "let" | "set")).ok_or_else(|| Error::new(5, "Invalid COM assignment type")))
                    .transpose()?
                    .unwrap_or("let");
                packet["invokeKind"] = json!(kind);
            }
            packet
        } else {
            return Err(Error::new(3251, "COM enumeration and this operation are not supported"));
        };
        if d.client.is_none() {
            let (client, platform) = Client::start(&executable, &json!({"progIds":d.allowed,"files":d.files}))?;
            d.client = Some(client);
            d.platform = Some(platform);
        }
        let result = d.client.as_mut().ok_or_else(|| Error::new(462, "COM broker is unavailable"))?.request(packet);
        match result {
            Ok(v) => {
                if let Some(remote) = v.get("remote").and_then(Json::as_u64).filter(|id| *id > 0) {
                    let id = if let Some((id, _)) = d.handles.iter().find(|(_, r)| **r == remote) {
                        *id
                    } else {
                        if d.handles.len() >= OBJECTS {
                            return Err(Error::new(7, "COM object budget exceeded"));
                        }
                        self.next = self.next.checked_add(1).ok_or_else(|| Error::new(7, "COM logical handle counter exhausted"))?;
                        d.handles.insert(self.next, remote);
                        self.next
                    };
                    Ok(json!({"com":id}))
                } else if v.get("nothing") == Some(&json!(true)) {
                    Ok(v)
                } else {
                    scalar(&v)?;
                    Ok(v)
                }
            }
            Err(e) => {
                if e.number == 462 {
                    d.client = None;
                    d.handles.clear();
                    d.platform = None;
                }
                Err(e)
            }
        }
    }
}
impl Doc {
    fn encode(&self, v: &Json) -> Result<Json> {
        if let Some(id) = v.get("com").and_then(Json::as_u64) {
            let id = self.handles.get(&id).ok_or_else(|| Error::new(91, "COM argument belongs to another document or expired"))?;
            Ok(json!({"remote":id}))
        } else {
            scalar(v)?;
            Ok(v.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logical_references_are_scoped_to_the_document_and_never_reused() {
        let mut s = State { executable: Some("not-started".into()), ..Default::default() };
        s.configure(1, &json!(["VBScript.RegExp"])).unwrap();
        s.configure(2, &json!(["VBScript.RegExp"])).unwrap();
        s.docs.get_mut(&1).unwrap().handles.insert(10, 1);
        assert_eq!(
            s.call(1, &json!({"op":"member","object":{"com":10},"member":"Clear","args":vec![json!({"empty":true});33]}))["error"]["number"],
            450
        );
        assert_eq!(s.call(2, &json!({"op":"member","object":{"com":10},"member":"Test"}))["error"]["number"], 91);
        let p = json!({"com":10});
        assert_eq!(s.docs.get(&2).unwrap().encode(&p).unwrap_err().number, 91);
        s.collect(1, &json!(["com", 10]));
        assert_eq!(s.status(1)["objects"], 1);
        s.collect(1, &Json::Null);
        assert_eq!(s.status(1)["objects"], 0);
        s.reset(2);
        assert_eq!(s.status(2)["enabled"], true);
        s.close(2);
        assert_eq!(s.status(2)["enabled"], false);
    }
}
