//! VBA host state; workbook content is changed only by engine commands.
use crate::{EngineError, Result, Session};
pub use gridcraft_vba_bridge::designer;
pub use gridcraft_vba_bridge::forms::{Control, Form};
pub use gridcraft_vba_bridge::lists::{List, display as list_display};
mod containers;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
pub mod ado;
pub(crate) mod bindings;
#[cfg(not(target_arch = "wasm32"))]
pub mod com;
#[cfg(not(target_arch = "wasm32"))]
pub mod files;

#[derive(Clone, Debug)]
pub struct OpenForm {
    pub initial: Form,
    pub definition: Form,
    pub visible: bool,
    pub initialized: bool,
    pub(crate) bindings: BTreeMap<String, bindings::ControlBinding>,
    pub(crate) seen: std::sync::Weak<gridcraft_model::Workbook>,
    pub(crate) events: Vec<Json>,
}

pub type RuntimeCheckpoint = (Option<Arc<Vec<u8>>>, Json);

#[derive(Default)]
pub struct State {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) books: crate::cmd::vba::books::State,
    /// Set by the UI from its services; macros cannot enable a print backend.
    pub print_available: bool,
    pub preview_available: bool,
    /// Accepted BeforeClose for a pending Save Changes question.
    pub(crate) closing: BTreeMap<u64, Option<Arc<Vec<u8>>>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) workbook: BTreeMap<u64, crate::cmd::vba::workbook::Pending>,
    pub debug_console: BTreeMap<u64, Vec<String>>,
    pub debug_history: BTreeMap<u64, Json>,
    #[cfg(not(target_arch = "wasm32"))]
    pub files: files::State,
    #[cfg(not(target_arch = "wasm32"))]
    pub ado: ado::State,
    #[cfg(not(target_arch = "wasm32"))]
    pub com: com::State,
    /// Configured by the application environment, never by workbook content.
    pub executable: Option<std::path::PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    pub running: Option<crate::cmd::vba::runtime::Running>,
    #[cfg(not(target_arch = "wasm32"))]
    pub pending: Option<crate::cmd::vba::events::Pending>,
    pub driving: bool,
    pub opened: BTreeMap<u64, Option<Arc<Vec<u8>>>>,
    pub modal: Vec<String>,
    pub runtime: BTreeMap<u64, RuntimeCheckpoint>,
    pub approvals: BTreeMap<u64, Option<Arc<Vec<u8>>>>,
    pub disabled: BTreeSet<u64>,
    pub forms: BTreeMap<(u64, String), OpenForm>,
    pub binary_projects: BTreeMap<u64, Option<Arc<Vec<u8>>>>,
    pub binary_names: BTreeSet<(u64, String)>,
    pub binary_overrides: BTreeMap<u64, BTreeSet<String>>,
    pub form_errors: BTreeMap<(u64, String), String>,
    pub form_notes: BTreeMap<u64, Json>,
}

pub fn enabled(s: &Session) -> bool {
    s.active().is_some_and(|d| {
        !s.vba.disabled.contains(&d.uid) && (d.trust.allows_code() || s.vba.approvals.get(&d.uid).is_some_and(|p| p == &d.wb.vba_project))
    })
}

pub fn definitions(s: &Session) -> Result<Vec<Form>> {
    let mut forms = Vec::new();
    let mut bytes = 0usize;
    // Count names before loading source: a hostile workbook must not allocate thousands of designers.
    let items = crate::cmd::stash::keys(&s.doc()?.wb, "vbaform_");
    if items.more > 0 || items.found.len() > 32 {
        return Err(EngineError::Other("too many UserForms (limit 32)".into()));
    }
    let mut names = BTreeSet::new();
    for key in &items.found {
        let text = crate::cmd::stash::get(&s.doc()?.wb, key).ok_or_else(|| EngineError::Other("invalid or oversized UserForm source".into()))?;
        bytes = bytes.saturating_add(text.len());
        if bytes > 8 << 20 {
            return Err(EngineError::Other("UserForm sources exceed 8 MiB".into()));
        }
        let f = Form::parse(&text).map_err(EngineError::Other)?;
        if !names.insert(f.name.to_ascii_lowercase()) {
            return Err(EngineError::Other("duplicate UserForm name".into()));
        }
        forms.push(f);
    }
    Ok(forms)
}

pub fn prepare(s: &mut Session) -> Result<Json> {
    if crate::file_access::is_agent_request() {
        return Err(crate::EngineError::Other("VBA execution is unavailable to AI automation.".into()));
    }
    let uid = s.doc()?.uid;
    let live: BTreeSet<u64> = s.documents().iter().map(|d| d.uid).collect();
    s.vba.forms.retain(|(doc, _), _| live.contains(doc));
    s.vba.debug_console.retain(|doc, _| live.contains(doc));
    s.vba.debug_history.retain(|doc, _| live.contains(doc));
    s.vba.runtime.retain(|doc, _| live.contains(doc));
    s.vba.opened.retain(|doc, _| live.contains(doc));
    s.vba.approvals.retain(|doc, _| live.contains(doc));
    s.vba.disabled.retain(|doc| live.contains(doc));
    s.vba.binary_projects.retain(|doc, _| live.contains(doc));
    s.vba.binary_overrides.retain(|doc, _| live.contains(doc));
    s.vba.binary_names.retain(|(doc, _)| live.contains(doc));
    s.vba.form_errors.retain(|(doc, _), _| live.contains(doc));
    s.vba.form_notes.retain(|doc, _| live.contains(doc));
    let defs = definitions(s)?;
    let text_names: BTreeSet<_> = defs.iter().map(|f| f.name.to_ascii_lowercase()).collect();
    s.vba.forms.retain(|key, _| key.0 != uid || s.vba.binary_names.contains(key) || text_names.contains(&key.1));
    for form in defs {
        let key = (uid, form.name.to_ascii_lowercase());
        let changed = s.vba.forms.get(&key).is_none_or(|old| old.initial != form);
        if changed {
            s.vba.forms.insert(
                key,
                OpenForm {
                    initial: form.clone(),
                    definition: form,
                    visible: false,
                    initialized: false,
                    bindings: BTreeMap::new(),
                    seen: Default::default(),
                    events: Vec::new(),
                },
            );
        }
    }
    let mut inventory = Vec::new();
    for ((doc, _), f) in &s.vba.forms {
        if *doc == uid {
            inventory.push(json!({"name":f.definition.name,"controls":f.definition.controls.iter().map(|c|&c.name).collect::<Vec<_>>()}));
        }
    }
    for (doc, name) in s.vba.form_errors.keys() {
        if *doc == uid && !text_names.contains(name) {
            inventory.push(json!({"name":name,"controls":[]}));
        }
    }
    Ok(Json::Array(inventory))
}

pub fn form_call(s: &mut Session, p: &Json) -> Result<Json> {
    bindings::call(s, p)
}

pub(crate) fn form_call_inner(s: &mut Session, p: &Json) -> Result<Json> {
    let uid = s.doc()?.uid;
    // Charge allocations as well as text, so repeated empty AddItem calls are bounded too.
    let used: usize = s
        .vba
        .forms
        .iter()
        .filter(|((doc, _), _)| *doc == uid)
        .map(|(_, form)| {
            form.definition.caption.len()
                + form
                    .definition
                    .controls
                    .iter()
                    .map(|c| {
                        c.caption.len()
                            + c.tag.len()
                            + c.tip.len()
                            + c.group_name.len()
                            + c.row_source.len()
                            + c.control_source.len()
                            + c.value.as_str().map(str::len).unwrap_or(32)
                            + c.list.bytes()
                    })
                    .sum::<usize>()
        })
        .sum();
    let name = p.get("form").and_then(Json::as_str).ok_or_else(|| EngineError::Other("missing form name".into()))?;
    if let Some(reason) = s.vba.form_errors.get(&(uid, name.to_ascii_lowercase())) {
        return Err(EngineError::Other(format!("UserForm {name} cannot be imported: {reason}")));
    }
    let f = s
        .vba
        .forms
        .get_mut(&(uid, name.to_ascii_lowercase()))
        .ok_or_else(|| EngineError::Other(format!("UserForm {name} has no supported designer; inspect vba.formDiagnostics")))?;
    let member = p.get("member").and_then(Json::as_str).unwrap_or("").to_ascii_lowercase();
    let op = p.get("op").and_then(Json::as_str).unwrap_or("get");
    let value = p.get("value").cloned().unwrap_or(Json::Null);
    if let Some(result) = containers::access(&mut f.definition, p) {
        return result.map_err(EngineError::Other);
    }
    if op == "control" {
        let control = f
            .definition
            .controls
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&member))
            .ok_or_else(|| EngineError::Other("unknown control".into()))?;
        return Ok(json!(control.name));
    }
    if let Some(control) = p.get("control").and_then(Json::as_str) {
        if op == "set" && member == "value" && value == json!(true) {
            let option = f
                .definition
                .controls
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(control) && c.kind == "OptionButton")
                .map(|c| (c.parent.clone(), c.group_name.clone()));
            if let Some((parent, group)) = option {
                for peer in &mut f.definition.controls {
                    if peer.kind == "OptionButton" && peer.parent == parent && peer.group_name == group && !peer.name.eq_ignore_ascii_case(control) {
                        peer.value = json!(false);
                    }
                }
            }
        }
        let c = f
            .definition
            .controls
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(control))
            .ok_or_else(|| EngineError::Other("unknown form control".into()))?;
        if matches!(c.kind.as_str(), "ComboBox" | "ListBox")
            && !matches!(member.as_str(), "caption" | "enabled" | "visible" | "name" | "tag" | "controltiptext" | "left" | "top" | "width" | "height")
        {
            if !c.row_source.is_empty() && (op == "call" || op == "set" && matches!(member.as_str(), "list" | "column")) {
                return Err(EngineError::Other("detach RowSource before changing list items".into()));
            }
            let args = p.get("args").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
            let budget = (4usize << 20).saturating_sub(used.saturating_sub(c.list.bytes()));
            return c.list.access(c.kind == "ComboBox", op, &member, args, &value, budget).map_err(EngineError::Other);
        }
        if op == "set" {
            let old_bytes = if member == "caption" {
                c.caption.len()
            } else if member == "tag" {
                c.tag.len()
            } else if member == "controltiptext" {
                c.tip.len()
            } else {
                c.value.as_str().map(str::len).unwrap_or(32)
            };
            let new_bytes = value.as_str().map(str::len).unwrap_or(32);
            if used.saturating_sub(old_bytes).saturating_add(new_bytes) > 4 << 20 {
                return Err(EngineError::Other("UserForm control state exceeds 4 MiB".into()));
            }
        }
        match (op, member.as_str()) {
            ("get", "name") => Ok(json!(c.name)),
            ("get", "tag") => Ok(json!(c.tag)),
            ("get", "controltiptext") => Ok(json!(c.tip)),
            ("get", "multiline") if c.kind == "TextBox" => Ok(json!(c.multi_line)),
            ("get", "maxlength") if c.kind == "TextBox" => Ok(json!(c.max_length)),
            ("get", "groupname") if c.kind == "OptionButton" => Ok(json!(c.group_name)),
            ("get", "left" | "top" | "width" | "height") => Ok(json!(match member.as_str() {
                "left" => c.left,
                "top" => c.top,
                "width" => c.width,
                _ => c.height,
            })),
            ("set", "left" | "top" | "width" | "height") => {
                let n = value
                    .as_f64()
                    .filter(|n| n.is_finite() && (0.0..=1500.0).contains(n))
                    .ok_or_else(|| EngineError::Other("invalid control coordinate".into()))? as f32;
                match member.as_str() {
                    "left" => c.left = n,
                    "top" => c.top = n,
                    "width" => c.width = n,
                    _ => c.height = n,
                };
                Ok(Json::Null)
            }
            ("set", "tag" | "controltiptext") => {
                let text = value.as_str().filter(|s| s.len() <= 65536).ok_or_else(|| EngineError::Other("invalid control text".into()))?.to_owned();
                if member == "tag" {
                    c.tag = text;
                } else {
                    c.tip = text;
                }
                Ok(Json::Null)
            }
            ("set", "multiline") if c.kind == "TextBox" => {
                c.multi_line = value.as_bool().ok_or_else(|| EngineError::Other("expected boolean".into()))?;
                Ok(Json::Null)
            }
            ("set", "maxlength") if c.kind == "TextBox" => {
                c.max_length = value.as_u64().filter(|n| *n <= 65536).ok_or_else(|| EngineError::Other("invalid MaxLength".into()))? as usize;
                Ok(Json::Null)
            }
            ("get", "value" | "text") => Ok(c.value.clone()),
            ("get", "caption") => Ok(json!(c.caption)),
            ("get", "enabled") => Ok(json!(c.enabled)),
            ("get", "visible") => Ok(json!(c.visible)),
            ("set", "value" | "text") if value.is_string() || value.is_boolean() || value.is_number() || value.is_null() => {
                if value.as_str().is_some_and(|v| v.len() > 65536) {
                    return Err(EngineError::Other("control text exceeds 64 KiB".into()));
                }
                c.value = value;
                Ok(Json::Null)
            }
            ("set", "caption") => {
                c.caption = value.as_str().filter(|v| v.len() <= 65536).ok_or_else(|| EngineError::Other("invalid caption".into()))?.into();
                Ok(Json::Null)
            }
            ("set", "enabled") => {
                c.enabled = value.as_bool().ok_or_else(|| EngineError::Other("expected boolean".into()))?;
                Ok(Json::Null)
            }
            ("set", "visible") => {
                c.visible = value.as_bool().ok_or_else(|| EngineError::Other("expected boolean".into()))?;
                Ok(Json::Null)
            }
            _ => Err(EngineError::Other(format!("unsupported control member: {member}"))),
        }
    } else {
        match (op, member.as_str()) {
            ("get", "caption") => Ok(json!(f.definition.caption)),
            ("get", "name") => Ok(json!(f.definition.name)),
            ("get", "width") => Ok(json!(f.definition.width)),
            ("get", "height") => Ok(json!(f.definition.height)),
            ("set", "width" | "height") => {
                let n = value
                    .as_f64()
                    .filter(|n| n.is_finite() && (0.0..=1500.0).contains(n))
                    .ok_or_else(|| EngineError::Other("invalid form dimension".into()))? as f32;
                if member == "width" {
                    f.definition.width = n;
                } else {
                    f.definition.height = n;
                }
                Ok(Json::Null)
            }
            ("get", "visible") => Ok(json!(f.visible)),
            ("call", "load") => {
                let initialize = !f.initialized;
                f.initialized = true;
                Ok(json!(initialize))
            }
            ("call", "show") => {
                let modal = p.get("args").and_then(Json::as_array).and_then(|a| a.first()).and_then(Json::as_i64).unwrap_or(0) == 1;
                if modal && !s.vba.modal.iter().any(|f| f.eq_ignore_ascii_case(name)) {
                    s.vba.modal.push(name.to_ascii_lowercase());
                }
                f.visible = true;
                Ok(Json::Null)
            }
            ("call", "hide") => {
                s.vba.modal.retain(|f| !f.eq_ignore_ascii_case(name));
                f.visible = false;
                Ok(Json::Null)
            }
            ("call", "unload") => {
                s.vba.modal.retain(|f| !f.eq_ignore_ascii_case(name));
                f.visible = false;
                f.initialized = false;
                f.definition = f.initial.clone();
                f.bindings.clear();
                f.seen = Default::default();
                f.events.clear();
                Ok(Json::Null)
            }
            ("set", "caption") => {
                if used.saturating_sub(f.definition.caption.len()).saturating_add(value.as_str().map(str::len).unwrap_or(0)) > 4 << 20 {
                    return Err(EngineError::Other("UserForm control state exceeds 4 MiB".into()));
                }
                f.definition.caption =
                    value.as_str().filter(|v| v.len() <= 65536).ok_or_else(|| EngineError::Other("invalid caption".into()))?.into();
                Ok(Json::Null)
            }
            _ => Err(EngineError::Other(format!("unsupported form member: {member}"))),
        }
    }
}

impl State {
    pub fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.running.is_some() || self.pending.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    pub fn awaiting_input(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.running.as_ref().is_some_and(|r| r.waiting())
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
}

/// Rebind process-local Excel sheet indexes to the same live sheet after a tab rename/move.
/// A deleted identity becomes an impossible sheet name, never a newly created namesake.
pub fn runtime_state(s: &Session) -> Json {
    let Some(d) = s.active() else {
        return Json::Null;
    };
    let Some((_, saved)) = s.vba.runtime.get(&d.uid).filter(|(project, _)| project == &d.wb.vba_project) else {
        return Json::Null;
    };
    let mut state = saved.clone();
    let ids = state.get("sheetUids").and_then(Json::as_array).cloned().unwrap_or_default();
    if let Some(names) = state.get_mut("sheets").and_then(Json::as_array_mut) {
        for (name, id) in names.iter_mut().zip(ids) {
            if let Some(id) = id.as_u64() {
                *name =
                    json!(d.wb.sheets.iter().find(|sh| sh.uid.get() == id).map(|sh| sh.name.clone()).unwrap_or_else(|| format!("\0deleted:{id}")));
            }
        }
    }
    if let Some(books) = state.get_mut("books").and_then(Json::as_array_mut) {
        for book in books {
            let uid = book.get("uid").and_then(Json::as_str).and_then(|s| s.parse::<u64>().ok());
            let doc = uid.and_then(|uid| s.documents().iter().find(|d| d.uid == uid));
            let ids = book.get("sheetUids").and_then(Json::as_array).cloned().unwrap_or_default();
            if let Some(names) = book.get_mut("sheets").and_then(Json::as_array_mut) {
                for (name, id) in names.iter_mut().zip(ids) {
                    if let Some(id) = id.as_u64() {
                        *name = json!(
                            doc.and_then(|d| d.wb.sheets.iter().find(|sh| sh.uid.get() == id))
                                .map(|s| s.name.clone())
                                .unwrap_or_else(|| format!("\0deleted:{id}"))
                        );
                    }
                }
            }
        }
    }
    state
}
pub fn pin_runtime(s: &Session, mut state: Json) -> Result<Json> {
    let d = s.doc()?;
    let names = state.get("sheets").and_then(Json::as_array).ok_or_else(|| EngineError::Other("invalid runtime sheet references".into()))?;
    let ids = names
        .iter()
        .map(|name| {
            name.as_str().and_then(|name| {
                d.wb.sheets
                    .iter()
                    .find(|sh| sh.name == name)
                    .map(|sh| sh.uid.get())
                    .or_else(|| name.strip_prefix("\0deleted:").and_then(|n| n.parse::<u64>().ok()))
            })
        })
        .collect::<Vec<_>>();
    state["sheetUids"] = json!(ids);
    if let Some(books) = state.get_mut("books").and_then(Json::as_array_mut) {
        for book in books {
            let uid = book.get("uid").and_then(Json::as_str).and_then(|s| s.parse::<u64>().ok());
            let doc = uid.and_then(|uid| s.documents().iter().find(|d| d.uid == uid));
            let names = book.get("sheets").and_then(Json::as_array).ok_or_else(|| EngineError::Other("invalid workbook sheet context".into()))?;
            let ids = names
                .iter()
                .map(|n| {
                    n.as_str().and_then(|n| {
                        doc.and_then(|d| d.wb.sheets.iter().find(|sh| sh.name == n).map(|sh| sh.uid.get()))
                            .or_else(|| n.strip_prefix("\0deleted:").and_then(|n| n.parse::<u64>().ok()))
                    })
                })
                .collect::<Vec<_>>();
            book["sheetUids"] = json!(ids);
        }
    }

    if serde_json::to_vec(&state).map_err(|e| EngineError::Other(e.to_string()))?.len() > 4 << 20 {
        return Err(EngineError::Other("runtime checkpoint exceeds 4 MiB".into()));
    }
    Ok(state)
}

/// Debug snapshots contain previews of live slots, never evaluated property expressions.
pub fn debug_state(s: &Session) -> Json {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::cmd::vba::debugger::state(s)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
        json!({"running":false,"paused":false})
    }
}
