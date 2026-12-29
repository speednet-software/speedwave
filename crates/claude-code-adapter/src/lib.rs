//! Claude Code adapter: translates the `stream-json` of Claude Code into the Speedwave harness protocol.

mod answers;
mod argv;
mod commands;
mod control;
mod control_request;
mod discovery;
mod export;
mod flags;
mod history;
mod lines;
mod model_command;
mod model_tracker;
mod parser;
mod result;
mod session;
mod system;
mod tool_input;
mod turn_error;
mod usage;
mod workflow_progress;

pub use argv::{claude_args, Launch, LaunchRefused};
pub use control::Timeouts;
pub use control_request::{
    control_request_message, parse_ask_user_questions, try_parse_control_request, ControlRequest,
};
pub use flags::{CLAUDE_BINARY, CONTAINER_PROJECT_DIR, DEFAULT_FLAGS, MCP_CONFIG_PATH};
pub use parser::{LogEntry, StreamParser};
pub use session::{run, Config};
pub use tool_input::{normalize_tool_input, tool_kind};
