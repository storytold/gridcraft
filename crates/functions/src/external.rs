//! Functions served from outside this crate. A host (the plugin crate) registers them at run
//! time and [`crate::lookup`] finds them after the built-in ones. This module only stores the
//! registrations and forwards calls, so `functions` stays pure.
//!
//! [`FnSpec`] holds `&'static str`s, so a registered function is leaked and lives for the rest
//! of the process. A name registers once, which bounds the leak by [`MAX_EXTERNAL`] functions.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, PoisonError, RwLock, RwLockReadGuard};

use gridcraft_core::{CellError, Value};

use crate::{Category, FnSpec};

/// The most external functions the registry accepts.
pub const MAX_EXTERNAL: usize = 4096;

/// Runs external functions. It must not panic and must return in bounded time: its caller is
/// the calculation engine.
pub trait ExternalCaller: Send + Sync {
    /// `name` is the registered (upper-case) name. A range arrives whole, as a `Value::Array`.
    fn call(&self, name: &str, args: &[Value]) -> Value;
}

/// What a host declares about one of its functions.
pub struct ExternalSpec {
    /// Letters, digits, `_` and `.`, starting with a letter; at most 64 characters.
    pub name: String,
    pub min_args: usize,
    pub max_args: usize,
    /// Evaluated again on every recalculation, as `RAND` is.
    pub volatile: bool,
    pub signature: String,
    pub description: String,
}

type Registry = HashMap<&'static str, (&'static FnSpec, Arc<dyn ExternalCaller>)>;

static REGISTRY: LazyLock<RwLock<Registry>> = LazyLock::new(Default::default);

// An insert is a single call, so a panic can't leave the map half-written: a poisoned lock is usable.
fn read() -> RwLockReadGuard<'static, Registry> {
    REGISTRY.read().unwrap_or_else(PoisonError::into_inner)
}

/// Registers `specs` as functions served by `caller` and returns the names it refused: one a
/// built-in or an earlier registration has, one that isn't a plain identifier, an inverted
/// arity, and anything past [`MAX_EXTERNAL`].
pub fn register_external(specs: Vec<ExternalSpec>, caller: Arc<dyn ExternalCaller>) -> Vec<String> {
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    let mut refused = Vec::new();
    for s in specs {
        let name = s.name.to_ascii_uppercase();
        let plain = name.len() <= 64
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '.');
        let taken = registry.contains_key(name.as_str()) || crate::registry().1.contains_key(name.as_str());
        if !plain || taken || s.min_args > s.max_args || registry.len() >= MAX_EXTERNAL {
            refused.push(s.name);
            continue;
        }
        let spec: &'static FnSpec = Box::leak(Box::new(FnSpec {
            name: leak(name),
            min_args: s.min_args,
            max_args: s.max_args,
            category: Category::AddIn,
            volatile: s.volatile,
            scalar_args: &[],
            value_args: &[],
            signature: leak(s.signature),
            description: leak(s.description),
            // Never reached: `crate::call` forwards an external function to its caller.
            imp: |_, _| Value::Error(CellError::Name),
        }));
        registry.insert(spec.name, (spec, caller.clone()));
    }
    refused
}

pub(crate) fn lookup(name: &str) -> Option<&'static FnSpec> {
    read().get(name).map(|e| e.0)
}

pub(crate) fn caller(name: &str) -> Option<Arc<dyn ExternalCaller>> {
    read().get(name).map(|e| e.1.clone())
}

/// Every registered external function, sorted by name.
pub fn all_external() -> Vec<&'static FnSpec> {
    let mut all: Vec<&'static FnSpec> = read().values().map(|e| e.0).collect();
    all.sort_by_key(|f| f.name);
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arg, Ctx, call, lookup};

    struct NoCtx;
    impl Ctx for NoCtx {
        fn date_system(&self) -> gridcraft_core::DateSystem {
            Default::default()
        }
        fn now_serial(&self) -> f64 {
            0.0
        }
        fn random(&mut self) -> f64 {
            0.0
        }
    }

    /// Answers with its first argument.
    struct Echo;
    impl ExternalCaller for Echo {
        fn call(&self, _: &str, args: &[Value]) -> Value {
            args.first().cloned().unwrap_or_default()
        }
    }

    fn spec(name: &str, min_args: usize, max_args: usize) -> ExternalSpec {
        ExternalSpec { name: name.into(), min_args, max_args, volatile: false, signature: String::new(), description: String::new() }
    }

    #[test]
    fn a_registered_function_is_found_and_called_with_its_arguments_whole() {
        assert!(register_external(vec![spec("ext_echo", 1, 1)], Arc::new(Echo)).is_empty());
        let f = lookup("Ext_Echo").unwrap();
        // A range isn't lifted into one call per cell.
        let range = Value::from(gridcraft_core::Array::row(vec![Value::Number(1.0), Value::Number(2.0)]));
        assert_eq!(call(f, &[Arg::reference(range.clone())], &mut NoCtx), range);
        assert_eq!(call(f, &[], &mut NoCtx), Value::Error(CellError::Value), "arity is checked first");
        // The prefix other spreadsheets write for add-in calls finds it, and never a built-in.
        assert!(lookup("_xludf.EXT_ECHO").is_some());
        assert!(lookup("_xludf.SUM").is_none());
        assert!(all_external().iter().any(|f| f.name == "EXT_ECHO"));
    }

    #[test]
    fn refuses_taken_names_and_bad_specs() {
        let bad = ["SUM", "", "1ABC", "HAS SPACE", "A(1)", &"X".repeat(65), "EXT_FIRST"];
        assert!(register_external(vec![spec("EXT_FIRST", 0, 0)], Arc::new(Echo)).is_empty());
        let mut specs: Vec<ExternalSpec> = bad.iter().map(|name| spec(name, 0, 0)).collect();
        specs.push(spec("EXT_INVERTED", 2, 1));
        assert_eq!(register_external(specs, Arc::new(Echo)).len(), bad.len() + 1);
        assert!(lookup("SUM").is_some_and(|f| f.category != Category::AddIn), "a built-in keeps its name");
    }
}
