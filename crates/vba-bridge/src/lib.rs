//! The VBA process boundary. No engine or UI types cross it.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod automation;
#[cfg(not(target_arch = "wasm32"))]
pub mod automation_process;
pub mod designer;
pub mod forms;
pub mod lists;
#[cfg(not(target_arch = "wasm32"))]
pub mod process;
