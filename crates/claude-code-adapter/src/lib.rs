//! Claude Code adapter: translates the `stream-json` of Claude Code into the Speedwave harness protocol.

mod argv;
mod control_request;
mod flags;
mod lines;
mod model_tracker;
mod parser;
mod relay;
mod result;
mod system;
mod tool_input;
mod turn_error;
mod usage;
mod workflow_progress;

pub use argv::{claude_args, FlagLikeValue, Launch};
pub use control_request::{
    control_request_message, parse_ask_user_questions, try_parse_control_request, ControlRequest,
};
pub use flags::{CLAUDE_BINARY, DEFAULT_FLAGS, MCP_CONFIG_PATH};
pub use parser::{LogEntry, StreamParser};
pub use relay::relay;
pub use tool_input::{normalize_tool_input, tool_kind};
