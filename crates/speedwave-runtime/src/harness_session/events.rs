use super::command::SlashCommand;
use super::launch::validate_session_id;
use super::permission::PermissionAsk;
use super::replies::Reply;
use crate::stream::{AskUserOption, AskUserQuestionItem, TurnErrorKind};
use serde::de::Error as _;
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use speedwave_harness_protocol as protocol;
use speedwave_harness_protocol::{
    AdapterMessage, NormalizedToolInput, TaskState, ToolKind, TurnOrigin, TurnUsage, UsageInfo,
    WorkflowAgent, WorkflowPhase,
};

const FRONT_KEYS: [(&str, &str); 3] = [
    ("active_form", "activeForm"),
    ("script_path", "scriptPath"),
    ("resume_from_run_id", "resumeFromRunId"),
];

/// Tool input the adapter normalized, serialized the way the front reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInput(NormalizedToolInput);

type KeyPair = (&'static str, &'static str);

/// One event of the conversation, serialized like the stream chunks the front reads.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "chunk_type", content = "data")]
pub enum StreamEvent {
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
        input: ToolInput,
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
    Result {
        /// Harness session id, empty when the harness reported none.
        session_id: String,
        /// Cost of the session so far.
        total_cost: Option<f64>,
        /// Token counts of the last response.
        usage: Option<Box<UsageInfo>>,
        /// Final text of the turn.
        #[serde(skip_serializing_if = "Option::is_none")]
        result_text: Option<String>,
        /// Size of the context window.
        #[serde(skip_serializing_if = "Option::is_none")]
        context_window_size: Option<u64>,
        /// Id of the last assistant message.
        #[serde(skip_serializing_if = "Option::is_none")]
        assistant_uuid: Option<String>,
        /// Token counts of the turn.
        #[serde(skip_serializing_if = "Option::is_none")]
        turn_usage: Option<TurnUsage>,
        /// Cost of the turn.
        #[serde(skip_serializing_if = "Option::is_none")]
        turn_cost: Option<f64>,
        /// Model that answered.
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Token counts that fill the context.
        #[serde(skip_serializing_if = "Option::is_none")]
        context_usage: Option<TurnUsage>,
        /// Provider response ids of the turn.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        response_ids: Vec<String>,
    },
    /// The agent asks the person questions.
    AskUserQuestion {
        /// Tool call id, the key of the answers.
        tool_id: String,
        /// The questions in order.
        questions: Vec<AskUserQuestionItem>,
        /// Question the person answers now.
        current_index: usize,
    },
    /// An error, optionally the end of the turn.
    Error {
        /// Text to show.
        content: String,
        /// Whether the error ended the turn.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        turn_ended: bool,
        /// Kind of the error.
        #[serde(skip_serializing_if = "Option::is_none")]
        kind: Option<TurnErrorKind>,
        /// Provider response ids of the turn.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        response_ids: Vec<String>,
    },
    /// The harness session started.
    SystemInit {
        /// Model of the session.
        model: String,
        /// Harness session id.
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// Commands the session accepts.
        #[serde(skip_serializing_if = "Option::is_none")]
        slash_commands: Option<Vec<SlashCommand>>,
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
        #[serde(skip_serializing_if = "Option::is_none")]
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
        input: ToolInput,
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
}

pub(super) enum Incoming {
    Stream(StreamEvent),
    Reply {
        request_id: String,
        reply: Reply,
    },
    Permission(PermissionAsk),
    ModelAccepted(String),
    Ended {
        exit_code: Option<i32>,
        signal: Option<i32>,
    },
    Ignored,
}

impl ToolInput {
    /// The input as the adapter sent it.
    pub fn normalized(&self) -> &NormalizedToolInput {
        &self.0
    }
}

impl From<NormalizedToolInput> for ToolInput {
    fn from(input: NormalizedToolInput) -> Self {
        Self(input)
    }
}

impl Serialize for ToolInput {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = serde_json::to_value(&self.0).map_err(S::Error::custom)?;
        camel_case_front_keys(&mut value);
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ToolInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        snake_case_front_keys(&mut value);
        serde_json::from_value(value)
            .map(Self)
            .map_err(D::Error::custom)
    }
}

fn camel_case_front_keys(value: &mut Value) {
    rename_front_keys(value, |(snake, camel)| (snake, camel));
}

fn snake_case_front_keys(value: &mut Value) {
    rename_front_keys(value, |(snake, camel)| (camel, snake));
}

fn rename_front_keys(value: &mut Value, direction: fn(KeyPair) -> KeyPair) {
    let Value::Object(map) = value else {
        return;
    };
    for pair in FRONT_KEYS {
        let (from, to) = direction(pair);
        if let Some(moved) = map.remove(from) {
            map.insert(to.to_string(), moved);
        }
    }
    if let Some(Value::Array(todos)) = map.get_mut("todos") {
        todos
            .iter_mut()
            .for_each(|todo| rename_front_keys(todo, direction));
    }
}

impl StreamEvent {
    pub(super) fn error(content: impl Into<String>) -> Self {
        Self::Error {
            content: content.into(),
            turn_ended: false,
            kind: None,
            response_ids: Vec::new(),
        }
    }

    pub(super) fn starts_turn(&self) -> bool {
        matches!(self, Self::TurnStarted { .. })
    }

    pub(super) fn belongs_to_a_turn(&self) -> bool {
        !matches!(
            self,
            Self::SystemInit { .. }
                | Self::RateLimit { .. }
                | Self::UserMessageCommit { .. }
                | Self::ControlChip { .. }
                | Self::QueueDrained { .. }
                | Self::TurnStarted { .. }
        )
    }

    pub(super) fn ends_awaiting(&self) -> bool {
        matches!(
            self,
            Self::Result { .. }
                | Self::Error {
                    turn_ended: true,
                    ..
                }
        )
    }
}

pub(super) fn classify(message: AdapterMessage) -> Incoming {
    match message {
        AdapterMessage::Ready { .. } => Incoming::Ignored,
        AdapterMessage::SessionEnded { exit_code, signal } => Incoming::Ended { exit_code, signal },
        AdapterMessage::PermissionRequest {
            request_id,
            tool_name,
            held_reason,
            ..
        } => Incoming::Permission(PermissionAsk {
            request_id,
            tool_name,
            held_reason,
        }),
        AdapterMessage::ModelCommandAccepted { model } => Incoming::ModelAccepted(model),
        AdapterMessage::ControlReply { request_id, result } => Incoming::Reply {
            request_id,
            reply: Reply::Control(result),
        },
        AdapterMessage::CommandList {
            request_id,
            commands,
        } => Incoming::Reply {
            request_id,
            reply: Reply::Commands(commands),
        },
        AdapterMessage::HistoryChunk {
            request_id,
            messages,
            last,
        } => Incoming::Reply {
            request_id,
            reply: Reply::History { messages, last },
        },
        AdapterMessage::OperationFailed {
            request_id, error, ..
        } => Incoming::Reply {
            request_id,
            reply: Reply::Failed(error),
        },
        other => stream_event(other).map_or(Incoming::Ignored, Incoming::Stream),
    }
}

fn stream_event(message: AdapterMessage) -> Option<StreamEvent> {
    match message {
        AdapterMessage::Text { content } => Some(StreamEvent::Text { content }),
        AdapterMessage::Thinking { content } => Some(StreamEvent::Thinking { content }),
        AdapterMessage::ToolStart {
            tool_id,
            tool_name,
            kind,
        } => Some(StreamEvent::ToolStart {
            tool_id,
            tool_name,
            kind,
        }),
        AdapterMessage::ToolInputDelta {
            tool_id,
            partial_json,
        } => Some(StreamEvent::ToolInputDelta {
            tool_id,
            partial_json,
        }),
        AdapterMessage::ToolInputComplete { tool_id, input } => {
            Some(StreamEvent::ToolInputComplete {
                tool_id,
                input: ToolInput(input),
            })
        }
        AdapterMessage::ToolResult {
            tool_id,
            content,
            is_error,
        } => Some(StreamEvent::ToolResult {
            tool_id,
            content,
            is_error,
        }),
        AdapterMessage::TurnEnd {
            session_id,
            total_cost,
            usage,
            result_text,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        } => Some(StreamEvent::Result {
            session_id: checked_session_id(session_id).unwrap_or_default(),
            total_cost,
            usage: usage.map(Box::new),
            result_text,
            context_window_size,
            assistant_uuid,
            turn_usage,
            turn_cost,
            model,
            context_usage,
            response_ids,
        }),
        AdapterMessage::AskUserQuestion {
            tool_id,
            questions,
            current_index,
        } => Some(StreamEvent::AskUserQuestion {
            tool_id,
            questions: questions.into_iter().map(question_item).collect(),
            current_index,
        }),
        AdapterMessage::Error {
            content,
            turn_ended,
            kind,
            response_ids,
        } => Some(StreamEvent::Error {
            content,
            turn_ended,
            kind: kind.map(error_kind),
            response_ids,
        }),
        AdapterMessage::ModelCommandRefused { reason } => {
            log::warn!("the harness did not switch the model for a typed /model command");
            Some(StreamEvent::error(reason))
        }
        AdapterMessage::SessionInit {
            model,
            session_id,
            slash_commands,
        } => Some(StreamEvent::SystemInit {
            model,
            session_id: checked_session_id(session_id),
            slash_commands: slash_commands
                .map(|commands| commands.into_iter().map(SlashCommand::from).collect()),
        }),
        AdapterMessage::RateLimit {
            status,
            rate_limit_type,
            utilization_percent,
            resets_at,
            overage_status,
            is_using_overage,
        } => Some(StreamEvent::RateLimit {
            status,
            rate_limit_type,
            utilization_percent,
            resets_at,
            overage_status,
            is_using_overage,
        }),
        AdapterMessage::UserMessageCommit { uuid } => Some(StreamEvent::UserMessageCommit { uuid }),
        AdapterMessage::TurnStarted { origin } => Some(StreamEvent::TurnStarted { origin }),
        AdapterMessage::SubagentActivity {
            parent_tool_id,
            tool_id,
            tool_name,
            kind,
            input,
        } => Some(StreamEvent::SubagentActivity {
            parent_tool_id,
            tool_id,
            tool_name,
            kind,
            input: ToolInput(input),
        }),
        AdapterMessage::TaskStatus {
            tool_id,
            status,
            summary,
        } => Some(StreamEvent::TaskStatus {
            tool_id,
            status,
            summary,
        }),
        AdapterMessage::WorkflowProgress {
            tool_id,
            phases,
            agents,
        } => Some(StreamEvent::WorkflowProgress {
            tool_id,
            phases,
            agents,
        }),
        AdapterMessage::Ready { .. }
        | AdapterMessage::SessionEnded { .. }
        | AdapterMessage::PermissionRequest { .. }
        | AdapterMessage::ModelCommandAccepted { .. }
        | AdapterMessage::ControlReply { .. }
        | AdapterMessage::CommandList { .. }
        | AdapterMessage::HistoryChunk { .. }
        | AdapterMessage::CurrentSession { .. }
        | AdapterMessage::OperationFailed { .. } => None,
    }
}

fn checked_session_id(id: Option<String>) -> Option<String> {
    id.filter(|id| !id.is_empty()).filter(|id| {
        let accepted = validate_session_id(id).is_ok();
        if !accepted {
            log::warn!(
                "dropped a session id the harness sent that its rules refuse, {} bytes",
                id.len()
            );
        }
        accepted
    })
}

fn question_item(question: protocol::Question) -> AskUserQuestionItem {
    AskUserQuestionItem {
        question: question.question,
        header: question.header,
        options: question
            .options
            .into_iter()
            .map(|option| AskUserOption {
                label: option.label,
                value: option.value,
            })
            .collect(),
        multi_select: question.multi_select,
    }
}

fn error_kind(kind: protocol::TurnErrorKind) -> TurnErrorKind {
    match kind {
        protocol::TurnErrorKind::AuthenticationFailed => TurnErrorKind::AuthenticationFailed,
    }
}
