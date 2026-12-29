/// Protocol version this build speaks.
pub const PROTOCOL_VERSION: u32 = 1;
/// Environment variable the adapter sets on a discovery run of the harness, so that the core
/// does not take that process for a user session.
pub const DISCOVERY_MARKER_ENV: &str = "SPW_SESSION_DISCOVERY";
/// Longest line in either direction, in bytes, without the line break.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Longest identifier (tool, request, message, session), in bytes.
pub const MAX_ID_LEN: usize = 256;
/// Longest model identifier, in bytes.
pub const MAX_MODEL_LEN: usize = 128;
/// Longest effort level, in bytes.
pub(crate) const MAX_EFFORT_LEN: usize = 32;
/// Longest working directory, in bytes.
pub(crate) const MAX_WORKING_DIR_LEN: usize = 4096;
/// Longest user message text, in bytes.
pub const MAX_USER_MESSAGE_BYTES: usize = 1_000_000;
/// Most content blocks in one user message.
pub(crate) const MAX_USER_BLOCKS: usize = 64;
/// Longest answer to one question, in bytes.
pub const MAX_ANSWER_BYTES: usize = 12 * 1024;
/// Most questions in one question event.
pub const MAX_QUESTIONS: usize = 4;
/// Most options in one question.
pub const MAX_OPTIONS: usize = 64;
/// Most commands in one command list.
pub const MAX_COMMANDS: usize = 4096;
/// Most messages in one history chunk.
pub const MAX_HISTORY_MESSAGES: usize = 500;
/// Most phases or agents in one workflow progress event.
pub const MAX_WORKFLOW_ENTRIES: usize = 256;
/// Most extra arguments for the harness process in one session start.
pub const MAX_LAUNCH_ARGS: usize = 64;
/// Longest extra argument for the harness process, in bytes.
pub const MAX_LAUNCH_ARG_BYTES: usize = 16 * 1024;
/// Longest settings document for the harness process, in bytes.
pub const MAX_LAUNCH_SETTINGS_BYTES: usize = 64 * 1024;
/// Longest error message of a failed operation, in bytes.
pub const MAX_ERROR_MESSAGE_BYTES: usize = 1024;
