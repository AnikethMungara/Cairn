//! The Cairn coding agent: Claude Messages API client, workspace-confined tools,
//! conversation helpers, checkpoints and API-key storage. No UI code lives here.

pub mod api;
pub mod convo;
pub mod key;
pub mod store;
pub mod tools;

pub use api::{ApiConfig, Event, Turn};
pub use convo::Checkpoint;
pub use tools::{Risk, ToolCall, ToolResult};
