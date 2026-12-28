//! An in-process engine session that answers the engine-level control-channel methods itself.

use std::sync::Arc;

use gridcraft_engine::{
    Session, Target,
    file_access::{self, AutomationRoots},
};
use serde_json::{Value, json};

use crate::backend::Backend;

/// Error for methods that need a window.
pub(crate) const NO_UI: &str = "no window in this session: open GridCraft with AI agents on (ArtCraft Launcher › Settings › AI agents) and run `gridcraft-cli mcp` without --headless";

/// Headless backend: a [`Session`] with one blank workbook to start with.
pub struct Headless {
    pub session: Session,
    roots: Option<Arc<AutomationRoots>>,
}

impl Default for Headless {
    fn default() -> Self {
        Self::new()
    }
}

impl Headless {
    /// A session with a blank workbook (`Book1`) open.
    pub fn new() -> Self {
        let mut session = Session::new();
        session.new_workbook();
        Self::with_session(session)
    }

    /// A session wrapping an existing one (e.g. with a file already open). A headless session
    /// installs the local Ink to Math adapter by default, so installing the model repairs it.
    pub fn with_session(mut session: Session) -> Self {
        let default_root = crate::agents::settings_dir().map(|dir| dir.join("models"));
        gridcraft_vlm::install_default(&mut session, default_root);
        Self { session, roots: None }
    }

    /// Apply read/write roots to every command, including generic and nested dispatch.
    pub fn with_automation_roots(mut self, roots: Option<Arc<AutomationRoots>>) -> Self {
        self.roots = roots;
        self
    }

    fn execute(&mut self, target: Target, id: &str, params: Value) -> Result<Value, String> {
        // Programmatic calls never open dialogs; anything a command queued for a UI is dropped.
        file_access::confine(self.roots.as_ref(), || self.session.execute_headless_in(target, id, params)).map_err(|e| e.to_string())
    }

    fn commands(&self, params: &Value) -> Value {
        let q = params.get("search").and_then(Value::as_str).map(str::to_ascii_lowercase);
        let list: Vec<Value> = self
            .session
            .commands()
            .into_iter()
            .filter(|c| {
                q.as_ref().is_none_or(|q| {
                    c.id.to_ascii_lowercase().contains(q.as_str())
                        || c.label.to_ascii_lowercase().contains(q.as_str())
                        || c.menu.iter().any(|m| m.to_ascii_lowercase().contains(q.as_str()))
                })
            })
            .map(|c| serde_json::to_value(c).unwrap_or_default())
            .collect();
        Value::Array(list)
    }
}

impl Backend for Headless {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let params = if params.is_null() { json!({}) } else { params };
        match method {
            "ping" => Ok(json!("pong")),
            crate::agents::FOLDERS_METHOD => Ok(crate::agents::folders_answer(self.roots.as_deref())),
            "engine.execute" => {
                let id = params.get("command").and_then(Value::as_str).ok_or("engine.execute: missing `command`")?.to_string();
                let p = params.get("params").cloned().unwrap_or_else(|| json!({}));
                if !(p.is_object() || p.is_null()) {
                    return Err(format!("engine.execute: `params` of `{id}` must be an object"));
                }
                let target = Target::from_json(&params).map_err(|e| e.to_string())?;
                self.execute(target, &id, p)
            }
            "engine.commands" => Ok(self.commands(&params)),
            "engine.journal" => Ok(Value::Array(self.session.journal.iter().map(|(id, p)| json!({"command": id, "params": p})).collect())),
            m if m.starts_with("ui.") || m.starts_with("app.screenshot") => Err(format!("{m}: {NO_UI}")),
            // Read-only engine methods (`document.inspect`, `sheet.read`, `cell.get`, …) are
            // commands with the same id.
            // Their params may name a `window` or `doc` to act in, except for the window commands,
            // whose own params those are.
            m if gridcraft_engine::find_command(m).is_some() => {
                if gridcraft_engine::windows::is_window_command(m) {
                    return self.execute(Target::Active, m, params);
                }
                let target = Target::from_json(&params).map_err(|e| e.to_string())?;
                let mut params = params;
                if let Some(o) = params.as_object_mut() {
                    o.remove("window");
                    o.remove("doc");
                }
                self.execute(target, m, params)
            }
            other => Err(format!("unknown method `{other}`")),
        }
    }

    fn has_ui(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        match &self.roots {
            None => "headless (in-process engine, no window; unrestricted filesystem)".to_string(),
            Some(roots) => format!(
                "headless (read root: {}; write root: {})",
                roots.read_root().map(|p| p.display().to_string()).unwrap_or_else(|| "none".into()),
                roots.write_root().map(|p| p.display().to_string()).unwrap_or_else(|| "none".into())
            ),
        }
    }
}
