use serde::Serialize;
use serde_json::Value;
use speedwave_harness_protocol as protocol;
use std::time::Duration;

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(15);
const GET_USAGE_TIMEOUT: Duration = Duration::from_secs(10);
const GET_CONTEXT_USAGE_TIMEOUT: Duration = Duration::from_secs(5);
const SET_MODEL_TIMEOUT: Duration = Duration::from_secs(20);
const APPLY_EFFORT_TIMEOUT: Duration = Duration::from_secs(10);
const GENERATE_TITLE_TIMEOUT: Duration = Duration::from_secs(30);
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const ADAPTER_REPLY_MARGIN: Duration = Duration::from_secs(2);
const LIST_COMMANDS_TIMEOUT: Duration = Duration::from_secs(60);
const EXPORT_HISTORY_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) const SUBTYPE_INITIALIZE: &str = "initialize";
const SUBTYPE_GET_USAGE: &str = "get_usage";
const SUBTYPE_GET_CONTEXT_USAGE: &str = "get_context_usage";
pub(super) const SUBTYPE_SET_MODEL: &str = "set_model";
pub(super) const SUBTYPE_APPLY_FLAG_SETTINGS: &str = "apply_flag_settings";
pub(super) const SUBTYPE_GENERATE_SESSION_TITLE: &str = "generate_session_title";

/// A query to the control channel of the live session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlQuery {
    /// Session and account information.
    Initialize,
    /// Plan usage.
    Usage,
    /// Context usage by category.
    ContextUsage,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Timeouts {
    pub(super) initialize: Duration,
    pub(super) usage: Duration,
    pub(super) context_usage: Duration,
    pub(super) set_model: Duration,
    pub(super) apply_effort: Duration,
    pub(super) generate_title: Duration,
    pub(super) list_commands: Duration,
    pub(super) export_history: Duration,
    pub(super) margin: Duration,
    pub(super) ready: Duration,
}

/// How long a switch of the model of a live session can take before the chat input stops waiting for it.
pub const MODEL_SETTLE_WAIT: Duration = SET_MODEL_TIMEOUT.saturating_add(Duration::from_secs(1));

/// Why a control operation failed.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlError {
    /// The request did not reach the harness.
    Write(String),
    /// The harness did not answer in time.
    Timeout {
        /// Operation that timed out.
        subtype: String,
        /// Time waited.
        timeout: Duration,
    },
    /// The provider of the session has no answer to the question.
    NotAnswered {
        /// Operation that was not sent.
        subtype: String,
    },
    /// The session ended before the answer.
    SessionEnded,
    /// The harness rejected the request.
    Rejected(String),
    /// The answer was not understood.
    Malformed(String),
}

/// How a request to switch the model ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ModelSwitchOutcome {
    /// The harness confirmed the switch.
    Confirmed,
    /// The harness gave no answer in time.
    Unconfirmed,
    /// The harness or a policy of the organization refused the switch.
    Refused {
        /// Why it was refused.
        reason: String,
    },
}

impl ControlQuery {
    pub(super) fn subtype(self) -> &'static str {
        match self {
            Self::Initialize => SUBTYPE_INITIALIZE,
            Self::Usage => SUBTYPE_GET_USAGE,
            Self::ContextUsage => SUBTYPE_GET_CONTEXT_USAGE,
        }
    }

    pub(super) fn wire(self) -> protocol::ControlQuery {
        match self {
            Self::Initialize => protocol::ControlQuery::Initialize,
            Self::Usage => protocol::ControlQuery::Usage,
            Self::ContextUsage => protocol::ControlQuery::ContextUsage,
        }
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            initialize: INITIALIZE_TIMEOUT,
            usage: GET_USAGE_TIMEOUT,
            context_usage: GET_CONTEXT_USAGE_TIMEOUT,
            set_model: SET_MODEL_TIMEOUT,
            apply_effort: APPLY_EFFORT_TIMEOUT,
            generate_title: GENERATE_TITLE_TIMEOUT,
            list_commands: LIST_COMMANDS_TIMEOUT,
            export_history: EXPORT_HISTORY_TIMEOUT,
            margin: ADAPTER_REPLY_MARGIN,
            ready: READY_TIMEOUT,
        }
    }
}

impl Timeouts {
    pub(super) fn of_query(&self, query: ControlQuery) -> Duration {
        match query {
            ControlQuery::Initialize => self.initialize,
            ControlQuery::Usage => self.usage,
            ControlQuery::ContextUsage => self.context_usage,
        }
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Write(e) => write!(f, "failed to write control request: {e}"),
            Self::Timeout { subtype, timeout } => write!(
                f,
                "control request '{subtype}' got no response within {} ms",
                timeout.as_millis()
            ),
            Self::NotAnswered { subtype } => write!(
                f,
                "the provider of this session does not answer the control request '{subtype}'"
            ),
            Self::SessionEnded => write!(f, "chat session ended before the control response"),
            Self::Rejected(e) => write!(f, "Claude Code rejected the control request: {e}"),
            Self::Malformed(e) => write!(f, "control response was not understood: {e}"),
        }
    }
}

impl ControlError {
    /// Name of the error class, for the log.
    pub fn class(&self) -> &'static str {
        match self {
            Self::Write(_) => "Write",
            Self::Timeout { .. } => "Timeout",
            Self::NotAnswered { .. } => "NotAnswered",
            Self::SessionEnded => "SessionEnded",
            Self::Rejected(_) => "Rejected",
            Self::Malformed(_) => "Malformed",
        }
    }

    pub(super) fn from_wire(error: protocol::ControlError) -> Self {
        match error {
            protocol::ControlError::Write { message } => Self::Write(message),
            protocol::ControlError::Timeout {
                subtype,
                timeout_ms,
            } => Self::Timeout {
                subtype,
                timeout: Duration::from_millis(timeout_ms),
            },
            protocol::ControlError::SessionEnded => Self::SessionEnded,
            protocol::ControlError::Rejected { message } => Self::Rejected(message),
            protocol::ControlError::Malformed { message } => Self::Malformed(message),
        }
    }
}

impl std::error::Error for ControlError {}

pub(super) fn control_outcome(result: protocol::ControlResult) -> Result<Value, ControlError> {
    match result {
        protocol::ControlResult::Success { value } => Ok(value),
        protocol::ControlResult::Failure { error } => Err(ControlError::from_wire(error)),
    }
}

impl ModelSwitchOutcome {
    pub(super) fn of(answer: Result<Value, ControlError>) -> Result<Self, ControlError> {
        match answer {
            Ok(_) => Ok(Self::Confirmed),
            Err(ControlError::Timeout { .. }) => Ok(Self::Unconfirmed),
            Err(ControlError::Rejected(reason)) => Ok(Self::Refused { reason }),
            Err(e) => Err(e),
        }
    }

    pub(super) fn failure(answer: Result<Self, ControlError>) -> Option<String> {
        match answer {
            Ok(Self::Confirmed) => None,
            Ok(Self::Unconfirmed) => Some(format!(
                "Claude Code gave no answer within {} s",
                SET_MODEL_TIMEOUT.as_secs()
            )),
            Ok(Self::Refused { reason }) => Some(reason),
            Err(e) => Some(e.to_string()),
        }
    }
}

pub(super) fn generated_title(answer: &Value) -> Option<String> {
    answer["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
}
