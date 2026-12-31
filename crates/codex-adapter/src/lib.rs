//! Codex adapter: translates the `codex app-server` JSON-RPC of Codex into the Speedwave harness protocol.

mod cap;
mod launch;
mod mapper;
mod mode;
mod operations;
mod rpc;
mod server_requests;
mod session;
mod stderr;
mod tools;
mod usage;

pub use session::{run, Config, DEFAULT_LOG_FILTER};
