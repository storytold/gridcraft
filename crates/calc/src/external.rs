//! External (add-in) functions: formulas call them by name when no built-in function or
//! LAMBDA name matches. Plugins register them here (`crates/plugin`); the registry is
//! process-wide, like Excel's add-ins, so every evaluation path (cells, conditional formats,
//! validation, charts, the CLI's `eval`) sees them.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use gridcraft_core::Value;

/// A function provided from outside the built-in library.
pub trait ExternalFunction: Send + Sync {
    /// Calls the function with its evaluated arguments (ranges arrive as arrays). Never panics:
    /// a failure is an error value.
    fn call(&self, args: &[Value]) -> Value;
    /// Recalculated on every recalculation, like `RAND`.
    fn volatile(&self) -> bool {
        false
    }
    fn min_args(&self) -> usize {
        0
    }
    /// Excel allows at most 255 arguments.
    fn max_args(&self) -> usize {
        255
    }
}

type Registry = RwLock<HashMap<String, Arc<dyn ExternalFunction>>>;

fn registry() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| RwLock::new(HashMap::new()))
}

fn key(name: &str) -> String {
    name.trim().to_ascii_uppercase()
}

/// Registers (or replaces) the function called `name` (case-insensitive).
pub fn register(name: &str, f: Arc<dyn ExternalFunction>) {
    let mut reg = match registry().write() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    reg.insert(key(name), f);
}

/// Removes the function called `name`; true when it was registered.
pub fn unregister(name: &str) -> bool {
    let mut reg = match registry().write() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    reg.remove(&key(name)).is_some()
}

/// The function called `name`, if one is registered.
pub fn get(name: &str) -> Option<Arc<dyn ExternalFunction>> {
    let reg = match registry().read() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    reg.get(&key(name)).cloned()
}

/// Names of the registered functions, sorted.
pub fn names() -> Vec<String> {
    let reg = match registry().read() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let mut v: Vec<String> = reg.keys().cloned().collect();
    v.sort();
    v
}

// ---------------------------------------------------------------- the calling workbook

/// The workbook whose formulas are being calculated, as add-in functions are told
/// (`functions/call`'s `document`, plugin protocol 2.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CallingDocument {
    /// The local file it was opened from or last saved to (absolute); `None` for a workbook that
    /// has no file.
    pub path: Option<String>,
    /// Its name as the title bar shows it.
    pub name: String,
    /// An id that stays the same for the workbook while the app runs, saved or not.
    pub id: String,
}

thread_local! {
    static DOCUMENT: std::cell::RefCell<Option<Arc<CallingDocument>>> = const { std::cell::RefCell::new(None) };
    /// An add-in function returned explicit blanks during the formula being evaluated.
    static BLANKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The name of that call, so a defined LAMBDA shadowing it cannot inherit its blank flag.
    static BLANK_CALL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The external function whose code is running on this thread.
    static CURRENT_CALL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Puts the previous calling document back, also when the calculation unwinds.
struct Restore(Option<Arc<CallingDocument>>);

impl Drop for Restore {
    fn drop(&mut self) {
        let prev = self.0.take();
        DOCUMENT.with(|d| *d.borrow_mut() = prev);
    }
}

/// Runs `f` with `doc` as the calling workbook of the add-in functions it calculates (on this
/// thread), then puts the previous one back. Nests.
pub fn with_document<R>(doc: Option<CallingDocument>, f: impl FnOnce() -> R) -> R {
    let prev = DOCUMENT.with(|d| std::mem::replace(&mut *d.borrow_mut(), doc.map(Arc::new)));
    let _restore = Restore(prev);
    f()
}

/// The workbook being calculated on this thread, when the app said which ([`with_document`]).
pub fn document() -> Option<Arc<CallingDocument>> {
    DOCUMENT.with(|d| d.borrow().clone())
}

/// Called by an add-in function whose result holds explicit blanks: a formula that is the call
/// itself shows them blank instead of 0.
pub fn note_blanks() {
    let current = CURRENT_CALL.with(|c| c.borrow().clone()).unwrap_or_default();
    note_blanks_from(&current);
}

/// Marks the external function call running on this thread, for [`note_blanks`].
pub(crate) fn with_current_call<R>(name: &str, f: impl FnOnce() -> R) -> R {
    let prev = CURRENT_CALL.with(|c| c.borrow_mut().replace(name.to_string()));
    struct Restore(Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            CURRENT_CALL.with(|c| *c.borrow_mut() = prev);
        }
    }
    let _restore = Restore(prev);
    f()
}

/// [`note_blanks`] with the call's name, so the evaluator knows which call returned them.
pub fn note_blanks_from(name: &str) {
    BLANKS.with(|b| b.set(true));
    BLANK_CALL.with(|n| *n.borrow_mut() = Some(name.to_ascii_uppercase()));
}

/// Sets the explicit-blanks flag, returning it and the call that produced it.
pub(crate) fn swap_blanks_named(v: bool) -> (bool, Option<String>) {
    (BLANKS.with(|b| b.replace(v)), BLANK_CALL.with(|n| n.borrow_mut().take()))
}

/// Sets both pieces of explicit-blank metadata, returning the previous ones. A nested calculation
/// saves the outer call's name and restores it after collecting its own metadata.
pub(crate) fn swap_blanks_full(v: bool, name: Option<String>) -> (bool, Option<String>) {
    // Both pieces of explicit-blank metadata: swap the flag and put `name` in place, returning
    // what each held before. A nested calculation restores the outer call name this way.
    let old_name = BLANK_CALL.with(|n| std::mem::replace(&mut *n.borrow_mut(), name));
    (BLANKS.with(|b| b.replace(v)), old_name)
}

/// Sets the explicit-blanks flag, returning what it was (the recalculation keeps one per formula).
pub(crate) fn swap_blanks(v: bool) -> bool {
    swap_blanks_named(v).0
}

/// Clears nested blank metadata when a LAMBDA returns, so a shadowing LAMBDA cannot inherit the
/// plugin call's blank flag as if the root formula were the plugin call itself.
pub(crate) fn clear_blanks() {
    BLANKS.with(|b| b.set(false));
    BLANK_CALL.with(|n| n.borrow_mut().take());
}
