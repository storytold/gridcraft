//! GridCraft's MCP server.
//!
//! [Model Context Protocol](https://modelcontextprotocol.io) over stdio: newline-delimited
//! JSON-RPC 2.0, hand-written (no async runtime). The server exposes GridCraft as MCP tools and
//! resources and forwards everything to a [`Backend`]:
//!
//! - [`agents::Window`] talks to the open desktop app through its loopback JSON-lines control
//!   channel (the framework's server, found through the agent connection file, or a
//!   `gridcraft --control 7979` app): one `{"id","method","params"}` line in, one
//!   `{"id","ok","result"|"error"}` line out, after the challenge handshake (see
//!   `docs/control-protocol.md`).
//! - [`Headless`] hosts an in-process [`gridcraft_engine::Session`] and implements the
//!   engine-level control-channel methods itself, so agents can build workbooks without a window.
//!
//! Entry points: [`Server::serve`] (stdio loop) and [`Server::handle_line`] (one message).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod agents;
mod backend;
mod headless;
mod server;
mod tools;

pub use backend::Backend;
pub use headless::Headless;
pub use server::{COMMANDS_URI, FUNCTIONS_URI, PROTOCOL_VERSION, SUPPORTED_VERSIONS, Server, WORKBOOK_URI};
pub use tools::{ToolResult, call_tool, tool_definitions};

#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod folder_confinement_tests;

#[cfg(test)]
mod agents_tests;
