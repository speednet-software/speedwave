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
pub use events::{StreamEvent, ToolInput};
pub use launch::{check_start, validate_message_id, validate_session_id, CheckedStart};
pub use listing::{invalidate_commands, list_commands_without_session};
pub use picker::{AccountInfo, ModelRow, SessionInfo};
pub use session::{open, HarnessSession, InstanceSlot, SessionLog, SessionRequest};
pub use shared::PendingTitle;
pub use speedwave_harness_protocol::{
    HistoryBlock, HistoryMessage, HistoryRole, NormalizedToolInput, ResumeSnapshot, SubagentCall,
    TaskState, ToolKind, TurnOrigin, TurnUsage, WireContentBlock, WorkflowAgent, WorkflowPhase,
    MAX_MODEL_LEN,
};
pub use types::{
    OpenError, OperationError, OperationFailure, RunningOn, SessionEnd, SessionError, SessionEvent,
    SessionEvents,
};

#[cfg(test)]
mod tests;
