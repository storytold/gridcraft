//! Which commands automation may run: the `--allow-commands` list.
//!
//! `gridcraft-cli mcp --automation-read-root DIR --automation-write-root DIR --allow-commands LIST`
//! keeps an agent to the commands it was given. The folders it may reach are
//! [`crate::file_access::AutomationRoots`]; this module is the command half.
//!
//! While a [`CommandAllowlist`] is in force on a thread ([`confine`]), every command a client asks
//! for, and every command a stored piece of work runs (a script's steps, a macro's steps, a sheet
//! button's command), must be on the list. Those routes check their commands before running
//! anything ([`check_command`]). A command that runs its own helper commands (`chart.changeType`
//! calling `chart.set`) is one command to the list: its helpers are part of it and aren't checked
//! again. Without a list, every command may run.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::{EngineError, Result};

/// Longest command list accepted (bytes).
pub const MAX_LIST_BYTES: usize = 256 * 1024;

/// The commands automation may run: ids and `group.*` prefixes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandAllowlist {
    ids: BTreeSet<String>,
    prefixes: BTreeSet<String>,
}

impl CommandAllowlist {
    /// Parse `list` (ids and `group.*`, separated by commas, spaces or new lines; `#` starts a
    /// comment). Unknown ids, groups that match no command and an empty list are errors, so a
    /// typo never leaves the agent with less, or more, than meant.
    pub fn parse(list: &str) -> std::result::Result<Self, String> {
        if list.len() > MAX_LIST_BYTES {
            return Err(format!("command list too long: {} bytes (at most {MAX_LIST_BYTES})", list.len()));
        }
        let all: Vec<&str> = crate::command_specs().iter().map(|c| c.id).collect();
        let mut out = Self::default();
        for line in list.lines() {
            let line = line.split_once('#').map_or(line, |(before, _)| before);
            for item in line.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()) {
                if let Some(prefix) = item.strip_suffix(".*") {
                    if prefix.is_empty() || prefix.contains('*') {
                        return Err(format!("bad command group `{item}`: use `group.*`"));
                    }
                    let dotted = format!("{prefix}.");
                    if !all.iter().any(|id| id.starts_with(&dotted)) {
                        return Err(format!("`{item}` matches no command"));
                    }
                    out.prefixes.insert(dotted);
                } else if item.contains('*') {
                    return Err(format!("bad command pattern `{item}`: only a trailing `.*` is allowed"));
                } else if all.contains(&item) {
                    out.ids.insert(item.to_string());
                } else {
                    return Err(format!("unknown command `{item}` (gridcraft-cli commands lists them)"));
                }
            }
        }
        if out.ids.is_empty() && out.prefixes.is_empty() {
            return Err("the command list is empty".into());
        }
        Ok(out)
    }

    /// Whether `id` is on the list.
    pub fn allows(&self, id: &str) -> bool {
        self.ids.contains(id) || self.prefixes.iter().any(|p| id.starts_with(p.as_str()))
    }

    /// The listed ids and groups, sorted, for logs.
    pub fn describe(&self) -> Vec<String> {
        self.ids.iter().cloned().chain(self.prefixes.iter().map(|p| format!("{p}*"))).collect()
    }
}

thread_local! {
    /// The list in force on this thread; `None`: every command may run.
    static SCOPE: RefCell<Option<Arc<CommandAllowlist>>> = const { RefCell::new(None) };
}

/// Puts the scope it replaced back when dropped (also when the scoped work panics).
struct Restore(Option<Arc<CommandAllowlist>>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        SCOPE.with(|s| *s.borrow_mut() = previous);
    }
}

/// Run `f` with `list` in force on this thread (`None`: every command may run inside `f`).
pub fn confine<T>(list: Option<&Arc<CommandAllowlist>>, f: impl FnOnce() -> T) -> T {
    let _restore = Restore(SCOPE.with(|s| s.replace(list.cloned())));
    f()
}

/// The list in force on this thread, if any.
pub fn current() -> Option<Arc<CommandAllowlist>> {
    SCOPE.with(|s| s.borrow().clone())
}

/// May command `id` run here, for a client or as a step of stored work? Always, with no list in force.
pub fn check_command(id: &str) -> Result<()> {
    match current() {
        Some(list) if !list.allows(id) => {
            Err(EngineError::Other(format!("command `{id}` is not allowed: it is not on this session's --allow-commands list")))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
