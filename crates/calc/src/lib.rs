//! GridCraft's calculation engine: the evaluator (references, names, tables, LET/LAMBDA,
//! dynamic arrays) and dependency-driven recalculation with spills and cycle detection.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod eval;
mod pivotdata;
mod precision;
pub mod recalc;
mod spill_index;
mod trimrange;

pub use eval::{Area, CallGives, SPECIAL_FUNCTIONS, call_gives, is_known_function};
pub use gridcraft_functions::{WebFetcher, WebOrigin, WebReason, WebRequest};
pub use precision::DisplayedPrecision;
pub use recalc::{Bounded, Calc, Key, SavedFormulaReason, evaluate, evaluate_bounded, evaluate_expr, now_serial};

#[cfg(test)]
mod tests;
