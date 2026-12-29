//! Protocol between the Speedwave core and a harness adapter: JSON lines over stdio.

mod check;
mod consts;
mod control;
mod control_command;
mod line;
mod payload;
mod read;
mod schema;
mod to_adapter;
mod to_core;
mod tool;
mod version;

pub use check::{Reason, Violation};
pub use consts::{
    DISCOVERY_MARKER_ENV, MAX_ANSWER_BYTES, MAX_COMMANDS, MAX_EFFORT_LEN, MAX_ERROR_MESSAGE_BYTES,
    MAX_HISTORY_MESSAGES, MAX_ID_LEN, MAX_LAUNCH_ARGS, MAX_LAUNCH_ARG_BYTES,
    MAX_LAUNCH_SETTINGS_BYTES, MAX_LINE_BYTES, MAX_MODEL_LEN, MAX_OPTIONS, MAX_QUESTIONS,
    MAX_USER_BLOCKS, MAX_USER_MESSAGE_BYTES, MAX_WORKFLOW_ENTRIES, MAX_WORKING_DIR_LEN,
    PROTOCOL_VERSION,
};
pub use control::{ControlError, ControlQuery, ControlResult};
pub use control_command::parse_control_command;
pub use line::{
    decode_adapter_line, decode_core_line, encode_adapter_line, encode_core_line, AdapterReader,
    LineError,
};
pub use payload::{
    CommandInfo, CommandKind, HistoryBlock, HistoryMessage, HistoryRole, Operation, OperationError,
    OperationErrorCode, Question, QuestionOption, ResumeSnapshot, SubagentCall, TaskState,
    TurnErrorKind, TurnOrigin, TurnUsage, UsageInfo, WireContentBlock, WorkflowAgent,
    WorkflowPhase,
};
pub use read::{read_line, Line};
pub use schema::protocol_schema;
pub use to_adapter::{CoreMessage, PermissionDecision};
pub use to_core::AdapterMessage;
pub use tool::{NormalizedToolInput, TodoItem, ToolKind, WorkflowArg};
pub use version::{check_version, VersionError};
