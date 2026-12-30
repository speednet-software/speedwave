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
mod http_debug_collator;
mod lines;
mod model_command;
mod model_tracker;
mod parser;
mod result;
mod session;
mod session_id;
mod stderr;
mod system;
mod tail;
mod tool_input;
mod turn_error;
mod usage;
mod workflow_progress;

pub use control::Timeouts;
pub use flags::{CONTAINER_PROJECT_DIR, DEFAULT_FLAGS, MCP_CONFIG_PATH};
pub use history::{
    read_conversation, session_dir, summarize_transcript_head, HistoryError, TranscriptHead,
};
pub use session::{run, Config, DEFAULT_LOG_FILTER};
pub use session_id::{check_session_id, SessionIdError};
pub use tail::TranscriptTail;
