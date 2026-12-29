use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::control::ControlResult;
use crate::payload::{
    CommandInfo, HistoryMessage, Operation, OperationError, Question, TaskState, TurnErrorKind,
    TurnOrigin, TurnUsage, UsageInfo, WorkflowAgent, WorkflowPhase,
};
use crate::tool::{NormalizedToolInput, ToolKind};

/// A message from the adapter to the core.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdapterMessage {
    /// First message of every adapter.
    Ready {
        /// Protocol version the adapter speaks.
        protocol_version: u32,
    },
    /// Assistant text.
    Text {
        /// The text.
        content: String,
    },
    /// Assistant thinking.
    Thinking {
        /// The thinking text.
        content: String,
    },
    /// A tool call started.
    ToolStart {
        /// Tool call id.
        tool_id: String,
        /// Tool name as the harness calls it.
        tool_name: String,
        /// Kind by tool name; the kind of the complete input wins.
        kind: ToolKind,
    },
    /// A part of the tool input arrived.
    ToolInputDelta {
        /// Tool call id.
        tool_id: String,
        /// The raw part of the input.
        partial_json: String,
    },
    /// The whole tool input arrived.
    ToolInputComplete {
        /// Tool call id.
        tool_id: String,
        /// Normalized input.
        input: NormalizedToolInput,
    },
    /// A tool call finished.
    ToolResult {
        /// Tool call id.
        tool_id: String,
        /// Result text.
        content: String,
        /// Whether the tool reported an error.
        is_error: bool,
    },
    /// The turn ended.
    TurnEnd {
        /// Harness session id, absent when the harness reported none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// Cost of the session so far.
        total_cost: Option<f64>,
        /// Token counts of the last response.
        usage: Option<UsageInfo>,
        /// Final text of the turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_text: Option<String>,
        /// Size of the context window.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_window_size: Option<u64>,
        /// Id of the last assistant message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assistant_uuid: Option<String>,
        /// Token counts of the turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_usage: Option<TurnUsage>,
        /// Cost of the turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_cost: Option<f64>,
        /// Model that answered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Token counts that fill the context.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_usage: Option<TurnUsage>,
        /// Provider response ids of the turn.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        response_ids: Vec<String>,
    },
    /// The agent asks the person questions.
    AskUserQuestion {
        /// Tool call id, the key of the answers.
        tool_id: String,
        /// The questions in order.
        questions: Vec<Question>,
        /// Question the person answers now.
        current_index: usize,
    },
    /// An error, optionally the end of the turn.
    Error {
        /// Text to show.
        content: String,
        /// Whether the error ended the turn.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        turn_ended: bool,
        /// Kind of the error.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<TurnErrorKind>,
        /// Provider response ids of the turn.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        response_ids: Vec<String>,
    },
    /// The harness did not switch the model for a `/model` command the person typed.
    ModelCommandRefused {
        /// What the harness answered instead.
        reason: String,
    },
    /// The harness process ended; the turn in progress, if any, ended with it.
    SessionEnded {
        /// Exit code of the process, absent when a signal ended it or the status is unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        /// Number of the signal that ended the process, absent when it exited by itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
    },
    /// The harness session started.
    SessionInit {
        /// Model of the session.
        model: String,
        /// Harness session id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// Commands the session accepts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slash_commands: Option<Vec<CommandInfo>>,
    },
    /// A rate limit signal.
    RateLimit {
        /// Status as the harness reports it.
        status: String,
        /// Kind of the limit.
        rate_limit_type: Option<String>,
        /// Share of the limit used, 0 to 100.
        utilization_percent: Option<f64>,
        /// Reset time in epoch seconds.
        resets_at: Option<u64>,
        /// Overage status.
        overage_status: Option<String>,
        /// Whether overage is in use.
        is_using_overage: Option<bool>,
    },
    /// The harness stored a user message under an id.
    UserMessageCommit {
        /// Message id.
        uuid: String,
    },
    /// A command the harness handled itself.
    ControlChip {
        /// Command.
        command: String,
        /// Argument.
        argument: String,
        /// Message id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uuid: Option<String>,
    },
    /// A queued message was sent.
    QueueDrained {
        /// Harness session id.
        session_id: String,
        /// Text of the message.
        text: String,
    },
    /// A turn started.
    TurnStarted {
        /// Who started it.
        origin: TurnOrigin,
    },
    /// A subagent called a tool.
    SubagentActivity {
        /// Tool call id of the subagent.
        parent_tool_id: String,
        /// Tool call id.
        tool_id: String,
        /// Tool name as the harness calls it.
        tool_name: String,
        /// Kind of the tool.
        kind: ToolKind,
        /// Normalized input.
        input: NormalizedToolInput,
    },
    /// A task changed state.
    TaskStatus {
        /// Tool call id of the task.
        tool_id: String,
        /// New state.
        status: TaskState,
        /// Summary.
        summary: String,
    },
    /// A workflow made progress.
    WorkflowProgress {
        /// Tool call id of the workflow.
        tool_id: String,
        /// All phases.
        phases: Vec<WorkflowPhase>,
        /// All agents.
        agents: Vec<WorkflowAgent>,
    },
    /// The harness asks the core to decide on a tool call.
    PermissionRequest {
        /// Request id the answer carries.
        request_id: String,
        /// Tool call id.
        tool_id: String,
        /// Tool name as the harness calls it.
        tool_name: String,
        /// Kind of the tool.
        kind: ToolKind,
        /// Normalized input.
        input: NormalizedToolInput,
        /// Reason the harness holds the call for manual approval.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held_reason: Option<String>,
    },
    /// Answer to a control operation.
    ControlReply {
        /// Request id of the operation.
        request_id: String,
        /// Outcome.
        result: ControlResult,
    },
    /// Answer to a command list request.
    CommandList {
        /// Request id of the operation.
        request_id: String,
        /// The commands.
        commands: Vec<CommandInfo>,
    },
    /// A part of an exported conversation.
    HistoryChunk {
        /// Request id of the operation.
        request_id: String,
        /// Messages of this part, in order.
        messages: Vec<HistoryMessage>,
        /// Whether this is the last part.
        last: bool,
    },
    /// Answer to a current session id request.
    CurrentSession {
        /// Request id of the operation.
        request_id: String,
        /// Harness session id, when there is one.
        session_id: Option<String>,
    },
    /// A command list, history export or current session id request failed.
    OperationFailed {
        /// Request id of the operation.
        request_id: String,
        /// Operation that failed.
        operation: Operation,
        /// Why it failed.
        error: OperationError,
    },
}
