//! Synthetic protocol fixture only: this example does not implement or claim Windows COM.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
use gridcraft_vba_bridge::automation::{Backend, Error, Result};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default)]
struct Fixture {
    objects: BTreeMap<u64, String>,
    next: u64,
    links: BTreeMap<u64, Json>,
    indexed: BTreeMap<(u64, i64), Json>,
}
impl Backend for Fixture {
    fn platform(&self) -> &str {
        "test-fixture"
    }
    fn create(&mut self, _: &str) -> Result<Json> {
        self.next += 1;
        self.objects.insert(self.next, String::new());
        Ok(json!({"remote":self.next}))
    }
    fn attach(&mut self, _: &str) -> Result<Json> {
        self.objects.keys().next().map(|id| json!({"remote":id})).ok_or_else(|| Error::new(429, "No active fixture object"))
    }
    fn bind(&mut self, path: &str, _: Option<&str>, _: &BTreeSet<String>) -> Result<Json> {
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(path).and_then(|f| f.take(65537).read_to_string(&mut text)).map_err(|_| Error::new(53, "Cannot read fixture file"))?;
        if text.len() > 65536 {
            return Err(Error::new(7, "Fixture file is too large"));
        }
        self.next += 1;
        self.objects.insert(self.next, text);
        Ok(json!({"remote":self.next}))
    }
    fn invoke_typed(&mut self, id: u64, name: &str, args: &[Json], value: Option<&Json>, kind: Option<&str>) -> Result<Json> {
        if !self.objects.contains_key(&id) {
            return Err(Error::new(91, "Missing fixture object"));
        }
        if name.eq_ignore_ascii_case("link") {
            if let Some(v) = value {
                if kind != Some("set") {
                    return Err(Error::new(13, "Reference setter required"));
                }
                self.links.insert(id, v.clone());
                return Ok(json!({"empty":true}));
            }
            return Ok(self.links.get(&id).cloned().unwrap_or_else(|| json!({"nothing":true})));
        }
        if name.eq_ignore_ascii_case("indexed") {
            let key = args.first().and_then(Json::as_i64).ok_or_else(|| Error::new(450, "One index required"))?;
            if args.len() != 1 {
                return Err(Error::new(450, "One index required"));
            }
            if let Some(value) = value {
                self.indexed.insert((id, key), value.clone());
                return Ok(json!({"empty":true}));
            }
            return Ok(self.indexed.get(&(id, key)).cloned().unwrap_or_else(|| json!({"empty":true})));
        }
        if kind == Some("get") && name.eq_ignore_ascii_case("test") || kind == Some("method") && name.eq_ignore_ascii_case("pattern") {
            return Err(Error::new(438, "Wrong invocation kind"));
        }
        self.invoke(id, name, args, value)
    }
    fn invoke(&mut self, id: u64, name: &str, args: &[Json], value: Option<&Json>) -> Result<Json> {
        let state = self.objects.get_mut(&id).ok_or_else(|| Error::new(91, "Missing fixture object"))?;
        if name.eq_ignore_ascii_case("pattern") {
            if let Some(value) = value {
                *state = value.as_str().ok_or_else(|| Error::new(13, "Text required"))?.into();
                return Ok(json!({"empty":true}));
            }
            return Ok(json!(state));
        }
        if name.eq_ignore_ascii_case("test") {
            return Ok(json!(args.first().and_then(Json::as_str).is_some_and(|s| s.contains(state.as_str()))));
        }
        if name.eq_ignore_ascii_case("issame") {
            return Ok(json!(args.first().and_then(|v| v.get("remote")).and_then(Json::as_u64) == Some(id)));
        }
        if name.eq_ignore_ascii_case("self") {
            return Ok(json!({"remote":id}));
        }
        if name.eq_ignore_ascii_case("fail") {
            return Err(Error::new(5, "Synthetic COM failure"));
        }
        Err(Error::new(438, "Unknown fixture member"))
    }
    fn retain(&mut self, ids: &BTreeSet<u64>) {
        self.objects.retain(|id, _| ids.contains(id));
        self.links.retain(|id, _| ids.contains(id));
        self.indexed.retain(|(id, _), _| ids.contains(id));
    }
}
fn main() {
    if let Err(e) = gridcraft_vba_bridge::automation::serve(Fixture::default()) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
