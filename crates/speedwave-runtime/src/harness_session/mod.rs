mod command;
mod control;
mod events;
mod launch;
mod listing;
mod permission;
mod picker;
mod replies;
mod session;
mod shared;
mod types;

pub use command::{SlashCommand, SlashKind};
pub use control::{ControlError, ControlQuery, ModelSwitchOutcome, MODEL_SETTLE_WAIT};
pub use events::{claude_code_tool, StreamEvent, ToolInput};
pub use launch::{
    validate_launch_model, validate_message_id, validate_session_id, MAX_MODEL_ID_LEN,
};
pub use listing::{invalidate_commands, list_commands_without_session};
pub use picker::{picker_settings_arg, AccountInfo, ModelRow, SessionInfo};
pub use session::{open, HarnessSession, InstanceSlot, Resume, SessionRequest};
pub use shared::{PendingControl, PendingTitle};
pub use speedwave_harness_protocol::{
    HistoryBlock, HistoryMessage, HistoryRole, NormalizedToolInput, ResumeSnapshot, SubagentCall,
    TaskState, TodoItem, ToolKind, TurnOrigin, TurnUsage, WireContentBlock, WorkflowAgent,
    WorkflowArg, WorkflowPhase,
};
pub use types::{
    OpenError, OperationError, OperationFailure, SessionEnd, SessionError, SessionEvent,
    SessionEvents,
};

#[cfg(test)]
mod tests;
