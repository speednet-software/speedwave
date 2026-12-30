use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::tool::NormalizedToolInput;
use crate::tool::ToolKind;

/// Token counts of one provider response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageInfo {
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Tokens read from the cache.
    pub cache_read_tokens: Option<u64>,
    /// Tokens written to the cache.
    pub cache_write_tokens: Option<u64>,
}

/// Token counts of one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TurnUsage {
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Tokens read from the cache.
    pub cache_read_tokens: u64,
    /// Tokens written to the cache.
    pub cache_write_tokens: u64,
}

/// Totals of a resumed session, so the first turn after the resume reports its own usage and cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResumeSnapshot {
    /// Token counts of the whole session so far.
    pub usage: TurnUsage,
    /// Cost of the whole session so far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cost: Option<f64>,
    /// Model the session last used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Token counts that fill the context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<TurnUsage>,
}

/// Kind of a turn error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnErrorKind {
    /// The provider rejected the credentials.
    AuthenticationFailed,
}

/// Who started a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnOrigin {
    /// The person.
    User,
    /// A scheduled task.
    Scheduled,
    /// A background task that finished.
    TaskNotification,
}

/// State of a task or a workflow agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// Still running.
    Running,
    /// Finished.
    Completed,
    /// Failed.
    Error,
    /// Stopped.
    Stopped,
}

/// One option of a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    /// Text shown to the person.
    pub label: String,
    /// Value sent back as the answer.
    pub value: String,
}

/// One question the agent asks the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// Question text, also the key of its answer.
    pub question: String,
    /// Short header above the question.
    pub header: String,
    /// Options to choose from.
    pub options: Vec<QuestionOption>,
    /// Whether more than one option can be chosen.
    pub multi_select: bool,
}

/// One phase of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowPhase {
    /// Position of the phase.
    pub index: u32,
    /// Phase title.
    pub title: String,
}

/// One agent of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowAgent {
    /// Agent label.
    pub label: String,
    /// Phase the agent belongs to.
    pub phase_index: u32,
    /// Agent state.
    pub state: TaskState,
    /// Name of the last tool the agent called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool_name: Option<String>,
    /// Summary of the last tool call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool_summary: Option<String>,
    /// Number of tool calls so far.
    pub tool_calls: u32,
    /// Running time in milliseconds.
    pub duration_ms: u64,
    /// Start of the agent's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_preview: Option<String>,
}

/// Classification of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    /// Built into the harness.
    Builtin,
    /// A skill.
    Skill,
    /// A command file.
    Command,
    /// Provided by a plugin.
    Plugin,
    /// A named subagent.
    Agent,
}

/// One slash command the harness accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommandInfo {
    /// Name without the leading slash.
    pub name: String,
    /// One-line description.
    pub description: Option<String>,
    /// Hint shown after the name.
    pub argument_hint: Option<String>,
    /// Classification.
    pub kind: CommandKind,
    /// Owning plugin when the kind is `plugin`.
    pub plugin: Option<String>,
}

/// One call a subagent made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubagentCall {
    /// Tool call id.
    pub tool_id: String,
    /// Tool name as the harness calls it.
    pub tool_name: String,
    /// Kind of the tool.
    pub kind: ToolKind,
    /// Normalized input.
    pub input: NormalizedToolInput,
}

/// Role of a history message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryRole {
    /// The person.
    User,
    /// The agent.
    Assistant,
}

/// One block of a history message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoryBlock {
    /// Text.
    Text {
        /// The text.
        content: String,
    },
    /// Thinking.
    Thinking {
        /// The thinking text.
        content: String,
    },
    /// A tool call with its result.
    ToolUse {
        /// Tool call id.
        tool_id: String,
        /// Tool name as the harness calls it.
        tool_name: String,
        /// Kind of the tool.
        kind: ToolKind,
        /// Normalized input.
        input: NormalizedToolInput,
        /// Result text.
        result: Option<String>,
        /// Whether the tool reported an error.
        is_error: bool,
        /// Calls the subagent made.
        #[serde(default)]
        activities: Vec<SubagentCall>,
    },
    /// An error shown in the conversation.
    Error {
        /// Error text.
        content: String,
    },
    /// A control chip.
    ControlChip {
        /// Command.
        command: String,
        /// Argument.
        argument: String,
    },
    /// Who started the turn that follows.
    TurnOrigin {
        /// The origin.
        origin: TurnOrigin,
    },
}

/// One message of an exported conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryMessage {
    /// Who wrote it.
    pub role: HistoryRole,
    /// Plain text of the message.
    pub content: String,
    /// Blocks, when the message has more than text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<HistoryBlock>>,
    /// Time the harness recorded.
    pub timestamp: Option<String>,
    /// Message id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
    /// Model that wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Token counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TurnUsage>,
    /// Provider response ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_ids: Option<Vec<String>>,
}

/// One block of a user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireContentBlock {
    /// Text.
    Text {
        /// The text.
        text: String,
    },
}

/// An operation that answers with its own reply type and can fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// `list_commands`.
    ListCommands,
    /// `export_history`.
    ExportHistory,
    /// `current_session_id`.
    CurrentSessionId,
}

/// Why an operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OperationErrorCode {
    /// The request has a value the harness cannot use.
    InvalidRequest,
    /// The operation needs a session and none was started.
    NoSession,
    /// What the request names does not exist.
    NotFound,
    /// What the request names exists and could not be read.
    Unreadable,
    /// The harness did not answer in time.
    Timeout,
    /// The harness could not do it.
    Unavailable,
}

/// A failed operation: a code to branch on and a short message for the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OperationError {
    /// What went wrong.
    pub code: OperationErrorCode,
    /// A short description without user content.
    pub message: String,
}
