//! Portable, bounded COM broker protocol. Platform objects never cross this boundary.
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

pub const VERSION: u64 = 1;
pub const FRAME: usize = 1 << 20;
pub const OBJECTS: usize = 128;
#[derive(Clone, Debug)]
pub struct Error {
    pub number: i32,
    pub message: String,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(number: i32, message: impl Into<String>) -> Self {
        Self { number, message: message.into() }
    }
}
pub trait Backend {
    fn platform(&self) -> &str;
    fn create(&mut self, progid: &str) -> Result<Json>;
    fn attach(&mut self, _progid: &str) -> Result<Json> {
        Err(Error::new(429, "No running COM object is available"))
    }
    fn bind(&mut self, _path: &str, _progid: Option<&str>, _allowed: &BTreeSet<String>) -> Result<Json> {
        Err(Error::new(445, "This COM backend cannot bind files"))
    }
    fn invoke_typed(&mut self, id: u64, member: &str, args: &[Json], value: Option<&Json>, _kind: Option<&str>) -> Result<Json> {
        self.invoke(id, member, args, value)
    }
    fn invoke(&mut self, id: u64, member: &str, args: &[Json], value: Option<&Json>) -> Result<Json>;
    fn retain(&mut self, ids: &BTreeSet<u64>);
}
pub fn progids(v: &Json) -> Result<BTreeSet<String>> {
    let a = v.as_array().filter(|a| a.len() <= 32).ok_or_else(|| Error::new(5, "At most 32 explicit COM ProgIDs are required"))?;
    a.iter()
        .map(|v| {
            let s = v
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128 && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)))
                .ok_or_else(|| Error::new(5, "Invalid COM ProgID"))?;
            Ok(s.to_ascii_lowercase())
        })
        .collect()
}
pub fn scalar(v: &Json) -> Result<()> {
    match v {
        Json::Bool(_) => Ok(()),
        Json::Number(n) if n.as_f64().is_some_and(|n| n.is_finite() && n.abs() <= 9_007_199_254_740_991.) => Ok(()),
        Json::String(s) if s.len() <= 65536 && !s.contains('\0') => Ok(()),
        Json::Object(o)
            if o.len() == 1
                && (o.get("empty") == Some(&json!(true))
                    || o.get("nothing") == Some(&json!(true))
                    || o.get("remote").and_then(Json::as_u64).is_some_and(|id| id > 0)) =>
        {
            Ok(())
        }
        _ => Err(Error::new(13, "COM transport supports bounded scalars, Empty and object references; Null/arrays/ByRef require further support")),
    }
}
/// File binding is a separate, explicit host grant; arbitrary moniker strings are not paths.
pub fn canonical_file(path: &str) -> Result<String> {
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err(Error::new(52, "Invalid COM file path"));
    }
    let path = std::path::Path::new(path).canonicalize().map_err(|_| Error::new(53, "COM file not found"))?;
    if !path.is_file() {
        return Err(Error::new(70, "COM binding requires a regular file"));
    }
    let text = path.to_str().ok_or_else(|| Error::new(52, "COM file path is not Unicode"))?;
    // Canonical Windows paths carry a device prefix which older OLE moniker
    // implementations do not accept. Preserve the equivalent UNC/drive path.
    #[cfg(windows)]
    let text =
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") { format!(r"\\{unc}") } else { text.strip_prefix(r"\\?\").unwrap_or(text).to_owned() };
    Ok(text.to_owned())
}
pub fn file_paths(value: Option<&Json>) -> Result<BTreeSet<String>> {
    let Some(value) = value else { return Ok(BTreeSet::new()) };
    let paths = value.as_array().filter(|a| a.len() <= 32).ok_or_else(|| Error::new(5, "At most 32 explicit COM file paths are allowed"))?;
    paths.iter().map(|p| canonical_file(p.as_str().ok_or_else(|| Error::new(52, "COM file path must be a string"))?)).collect()
}
pub struct Server<B> {
    backend: B,
    allowed: Option<BTreeSet<String>>,
    files: BTreeSet<String>,
    last: u64,
}
impl<B: Backend> Server<B> {
    pub fn new(backend: B) -> Self {
        Self { backend, allowed: None, files: BTreeSet::new(), last: 0 }
    }
    pub fn handle(&mut self, p: &Json) -> Json {
        let id = p.get("id").and_then(Json::as_u64).unwrap_or(0);
        let result = self.request(p, id);
        match result {
            Ok(value) => json!({"v":VERSION,"id":id,"value":value}),
            Err(e) => json!({"v":VERSION,"id":id,"error":{"number":e.number,"message":e.message.chars().take(2048).collect::<String>()}}),
        }
    }
    fn request(&mut self, p: &Json, id: u64) -> Result<Json> {
        if p.get("v").and_then(Json::as_u64) != Some(VERSION) || id == 0 || id <= self.last {
            return Err(Error::new(5, "Invalid broker version or sequence"));
        }
        self.last = id;
        let mut frame = Frame(Vec::new());
        serde_json::to_writer(&mut frame, p).map_err(|_| Error::new(7, "COM frame exceeds 1 MiB"))?;
        drop(frame);
        let op = p.get("op").and_then(Json::as_str).unwrap_or("");
        if op == "initialize" {
            if self.allowed.is_some() {
                return Err(Error::new(5, "Broker is already initialized"));
            }
            let allowed = progids(p.get("progIds").unwrap_or(&Json::Null))?;
            let files = file_paths(p.get("files"))?;
            self.allowed = Some(allowed);
            self.files = files;
            return Ok(json!({"platform":self.backend.platform(),"version":VERSION}));
        }
        let allow = self.allowed.as_ref().ok_or_else(|| Error::new(70, "COM broker requires explicit initialization"))?;
        match op {
            "bind" => {
                let path = canonical_file(p.get("path").and_then(Json::as_str).ok_or_else(|| Error::new(52, "COM file path required"))?)?;
                if !self.files.contains(&path) || allow.is_empty() {
                    return Err(Error::new(70, "COM file is not authorized for this document"));
                }
                let name = match p.get("progid") {
                    None | Some(Json::Null) => None,
                    Some(v) => Some(v.as_str().filter(|s| !s.is_empty() && s.len() <= 128).ok_or_else(|| Error::new(5, "Invalid COM ProgID"))?),
                };
                if name.is_some_and(|n| !allow.contains(&n.to_ascii_lowercase())) {
                    return Err(Error::new(70, "COM ProgID is not authorized for this document"));
                }
                self.backend.bind(&path, name, allow)
            }
            "create" => {
                let name = p.get("progid").and_then(Json::as_str).filter(|s| s.len() <= 128).ok_or_else(|| Error::new(5, "ProgID required"))?;
                if !allow.contains(&name.to_ascii_lowercase()) {
                    return Err(Error::new(70, "COM ProgID is not authorized for this document"));
                }
                self.backend.create(name)
            }
            "attach" => {
                let name = p.get("progid").and_then(Json::as_str).filter(|s| s.len() <= 128).ok_or_else(|| Error::new(5, "ProgID required"))?;
                if !allow.contains(&name.to_ascii_lowercase()) {
                    return Err(Error::new(70, "COM ProgID is not authorized for this document"));
                }
                self.backend.attach(name)
            }
            "invoke" => {
                let id = p.get("object").and_then(Json::as_u64).filter(|id| *id > 0).ok_or_else(|| Error::new(91, "Invalid COM object"))?;
                let member = p
                    .get("member")
                    .and_then(Json::as_str)
                    .filter(|s| s.len() <= 128 && !s.contains('\0'))
                    .ok_or_else(|| Error::new(5, "Invalid COM member"))?;
                let args = p
                    .get("args")
                    .and_then(Json::as_array)
                    .filter(|a| a.len() <= 32)
                    .ok_or_else(|| Error::new(450, "COM requires at most 32 arguments"))?;
                for v in args {
                    scalar(v)?;
                }
                let value = p.get("value");
                if let Some(v) = value {
                    scalar(v)?;
                }
                let kind = p
                    .get("invokeKind")
                    .map(|v| {
                        v.as_str().filter(|k| matches!(*k, "get" | "method" | "let" | "set")).ok_or_else(|| Error::new(5, "Invalid COM call type"))
                    })
                    .transpose()?;
                if kind.is_some_and(|k| value.is_some() != matches!(k, "let" | "set")) {
                    return Err(Error::new(5, "COM call type conflicts with assignment"));
                }
                self.backend.invoke_typed(id, member, args, value, kind)
            }
            "retain" => {
                let ids = p
                    .get("objects")
                    .and_then(Json::as_array)
                    .filter(|a| a.len() <= OBJECTS)
                    .ok_or_else(|| Error::new(7, "Invalid COM object set"))?;
                let ids = ids
                    .iter()
                    .map(|v| v.as_u64().filter(|id| *id > 0).ok_or_else(|| Error::new(91, "Invalid COM object")))
                    .collect::<Result<BTreeSet<_>>>()?;
                self.backend.retain(&ids);
                Ok(json!({"empty":true}))
            }
            _ => Err(Error::new(438, "Unsupported COM broker operation")),
        }
    }
}
/// A bounded writer prevents serialization from allocating a frame beyond the transport limit.
pub struct Frame(pub Vec<u8>);
impl std::io::Write for Frame {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.0.len().saturating_add(b.len()) >= FRAME {
            return Err(std::io::Error::other("COM frame exceeds 1 MiB"));
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub fn serve(backend: impl Backend) -> std::io::Result<()> {
    use std::io::{BufRead, Read, Write};
    let mut server = Server::new(backend);
    let input = std::io::stdin();
    let output = std::io::stdout();
    let mut input = input.lock();
    let mut output = output.lock();
    for _ in 0..100_000 {
        let mut bytes = Vec::new();
        let n = input.by_ref().take(FRAME as u64 + 1).read_until(b'\n', &mut bytes)?;
        if n == 0 {
            return Ok(());
        }
        if bytes.len() > FRAME || bytes.last() != Some(&b'\n') {
            return Err(std::io::Error::other("Invalid COM frame"));
        }
        let p: Json = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
        let value = server.handle(&p);
        let mut frame = Frame(Vec::new());
        serde_json::to_writer(&mut frame, &value).map_err(std::io::Error::other)?;
        frame.0.push(b'\n');
        output.write_all(&frame.0)?;
        output.flush()?;
    }
    Err(std::io::Error::other("COM request count exceeded"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        calls: usize,
        invocations: Vec<Json>,
    }
    impl Backend for Fake {
        fn platform(&self) -> &str {
            "test-fixture"
        }
        fn create(&mut self, _: &str) -> Result<Json> {
            self.calls += 1;
            Ok(json!({"remote":1}))
        }
        fn invoke(&mut self, _: u64, _: &str, _: &[Json], _: Option<&Json>) -> Result<Json> {
            self.calls += 1;
            Ok(json!(true))
        }
        fn bind(&mut self, _: &str, _: Option<&str>, _: &BTreeSet<String>) -> Result<Json> {
            self.calls += 1;
            Ok(json!({"remote":1}))
        }
        fn invoke_typed(&mut self, id: u64, member: &str, args: &[Json], value: Option<&Json>, kind: Option<&str>) -> Result<Json> {
            self.invocations.push(json!({"args":args,"value":value,"kind":kind}));
            self.invoke(id, member, args, value)
        }
        fn retain(&mut self, _: &BTreeSet<u64>) {}
    }
    #[test]
    fn attach_requires_the_same_explicit_progid_grant_and_does_not_create() {
        let mut s = Server::new(Fake::default());
        s.handle(&json!({"v":1,"id":1,"op":"initialize","progIds":["Excel.Application"]}));
        assert_eq!(s.handle(&json!({"v":1,"id":2,"op":"attach","progid":"WScript.Shell"}))["error"]["number"], 70);
        assert_eq!(s.handle(&json!({"v":1,"id":3,"op":"attach","progid":"Excel.Application"}))["error"]["number"], 429);
        assert_eq!(s.backend.calls, 0);
    }
    #[test]
    fn grants_are_exact_and_broker_sequence_cannot_be_replayed() {
        let mut s = Server::new(Fake::default());
        assert_eq!(s.handle(&json!({"v":1,"id":1,"op":"create","progid":"VBScript.RegExp"}))["error"]["number"], 70);
        assert!(s.handle(&json!({"v":1,"id":2,"op":"initialize","progIds":["VBScript.RegExp"]})).get("value").is_some());
        assert!(s.handle(&json!({"v":1,"id":3,"op":"create","progid":"vbscript.regexp"})).get("value").is_some());
        assert_eq!(s.handle(&json!({"v":1,"id":4,"op":"create","progid":"WScript.Shell"}))["error"]["number"], 70);
        assert!(s.handle(&json!({"v":1,"id":4,"op":"create","progid":"VBScript.RegExp"})).get("error").is_some());
        assert_eq!(s.backend.calls, 1);
    }
    #[test]
    fn hostile_values_are_refused_before_dispatch() {
        let mut s = Server::new(Fake::default());
        s.handle(&json!({"v":1,"id":1,"op":"initialize","progIds":["VBScript.RegExp"]}));
        for (i, arg) in [Json::Null, json!([1]), json!({"remote":0}), json!("x".repeat(65537)), json!(9007199254740992_u64)].into_iter().enumerate() {
            assert!(s.handle(&json!({"v":1,"id":i+2,"op":"invoke","object":1,"member":"Test","args":[arg]})).get("error").is_some());
        }
        assert_eq!(s.backend.calls, 0);
        assert!(progids(&json!(["*"])).is_err());
        assert!(progids(&json!(["file:some-path"])).is_err());
    }
    #[test]
    fn file_binding_requires_independent_path_and_class_grants() {
        let path = std::env::temp_dir().join(format!("gridcraft-bind-protocol-{}.txt", std::process::id()));
        std::fs::write(&path, "fixture").unwrap();
        let mut denied = Server::new(Fake::default());
        denied.handle(&json!({"v":1,"id":1,"op":"initialize","progIds":["Example.App"]}));
        assert_eq!(denied.handle(&json!({"v":1,"id":2,"op":"bind","path":path}))["error"]["number"], 70);
        assert_eq!(denied.backend.calls, 0);
        let mut allowed = Server::new(Fake::default());
        assert!(allowed.handle(&json!({"v":1,"id":1,"op":"initialize","progIds":["Example.App"],"files":[path]})).get("value").is_some());
        assert_eq!(allowed.handle(&json!({"v":1,"id":2,"op":"bind","path":path,"progid":"Other.App"}))["error"]["number"], 70);
        assert_eq!(allowed.backend.calls, 0);
        assert_eq!(allowed.handle(&json!({"v":1,"id":3,"op":"bind","path":path}))["value"]["remote"], 1);
        assert_eq!(allowed.handle(&json!({"v":1,"id":4,"op":"bind","path":path,"progid":"example.app"}))["value"]["remote"], 1);
        assert_eq!(allowed.backend.calls, 2);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn indexed_setters_keep_indexes_value_and_putref_kind() {
        let mut s = Server::new(Fake::default());
        s.handle(&json!({"v":1,"id":1,"op":"initialize","progIds":["Example.App"]}));
        let packet = |id, kind: &str, value: Json| json!({"v":1,"id":id,"op":"invoke","object":1,"member":"Item","args":[2,"key"],"value":value,"invokeKind":kind});
        assert!(s.handle(&packet(2, "let", json!(9))).get("value").is_some());
        assert!(s.handle(&packet(3, "set", json!({"remote":2}))).get("value").is_some());
        assert!(s.handle(&packet(4, "set", json!({"nothing":true}))).get("value").is_some());
        assert_eq!(s.backend.invocations[0], json!({"args":[2,"key"],"value":9,"kind":"let"}));
        assert_eq!(s.backend.invocations[1]["kind"], "set");
        assert_eq!(s.backend.invocations[2]["value"], json!({"nothing":true}));
        assert_eq!(s.handle(&packet(5, "method", json!(9)))["error"]["number"], 5);
        assert_eq!(s.backend.calls, 3);
    }
}
