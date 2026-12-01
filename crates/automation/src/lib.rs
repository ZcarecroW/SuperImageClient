//! Automation (layer 3): the MCP server agents use (`superimage-cli mcp`) and the control
//! channel into the running app. See `docs/automation.md`.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod backend;
pub mod control;
pub mod mcp;

pub use backend::{Backend, BackendError, BridgeBackend, HeadlessBackend};
pub use control::{ControlClient, ControlError, ControlReply, ControlRequest, ControlServer};
pub use mcp::{Limits, McpServer};
