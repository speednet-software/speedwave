use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::control::ControlQuery;
use crate::payload::{ResumeSnapshot, WireContentBlock};

/// The core's decision on a tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "behavior", rename_all = "snake_case", deny_unknown_fields)]
pub enum PermissionDecision {
    /// Run the call.
    Allow,
    /// Do not run the call.
    Deny {
        /// Reason the agent sees.
        message: String,
    },
}

/// A message from the core to the adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CoreMessage {
    /// Starts the harness session.
    StartSession {
        /// Model to start with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Effort level to start with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        /// Harness session to resume.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_session_id: Option<String>,
        /// Message to resume from, only with a session to resume.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_at_message: Option<String>,
        /// Working directory in the harness container.
        working_dir: String,
        /// Extra arguments for the harness process, opaque to the protocol.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        launch_args: Vec<String>,
        /// Settings document for the harness process as JSON text, opaque to the protocol.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_settings: Option<String>,
        /// Totals of the session to resume, only with a session to resume.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_snapshot: Option<Box<ResumeSnapshot>>,
    },
    /// A message from the person.
    UserMessage {
        /// Content of the message.
        blocks: Vec<WireContentBlock>,
    },
    /// Interrupts the running turn.
    InterruptTurn,
    /// Changes the model of the live session.
    SetModel {
        /// Request id the reply carries.
        request_id: String,
        /// Model identifier.
        model: String,
    },
    /// Changes the effort level of the live session.
    SetEffort {
        /// Request id the reply carries.
        request_id: String,
        /// Effort level.
        level: String,
    },
    /// Answers one question of an `ask_user_question` event.
    AnswerQuestion {
        /// Tool call id of the event.
        tool_id: String,
        /// Position of the question.
        question_index: usize,
        /// The answer.
        answer: String,
    },
    /// Answers a permission request.
    AnswerPermission {
        /// Request id of the request.
        request_id: String,
        /// The decision.
        decision: PermissionDecision,
    },
    /// Queries the control channel.
    ControlQuery {
        /// Request id the reply carries.
        request_id: String,
        /// The query.
        query: ControlQuery,
    },
    /// Asks the harness for a session title.
    GenerateTitle {
        /// Request id the reply carries.
        request_id: String,
        /// What the session is about.
        description: String,
    },
    /// Asks for the commands the harness accepts.
    ListCommands {
        /// Request id the reply carries.
        request_id: String,
        /// True to bypass the adapter's cache of an earlier listing.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        refresh: bool,
    },
    /// Asks for the conversation of a session.
    ExportHistory {
        /// Request id the chunks carry.
        request_id: String,
        /// Harness session id.
        session_id: String,
    },
    /// Asks for the current harness session id.
    CurrentSessionId {
        /// Request id the reply carries.
        request_id: String,
    },
}
