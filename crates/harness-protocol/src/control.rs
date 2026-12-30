use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A query to the harness control channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlQuery {
    /// Session and account information.
    Initialize,
    /// Plan usage.
    Usage,
    /// Context usage by category.
    ContextUsage,
}

/// Why a control operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "class", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlError {
    /// The request did not reach the harness.
    Write {
        /// Reason.
        message: String,
    },
    /// The harness did not answer in time.
    Timeout {
        /// Operation that timed out.
        subtype: String,
        /// Time waited in milliseconds.
        timeout_ms: u64,
    },
    /// The session ended before the answer.
    SessionEnded,
    /// The harness rejected the request.
    Rejected {
        /// Reason from the harness.
        message: String,
    },
    /// The answer was not understood.
    Malformed {
        /// Reason.
        message: String,
    },
}

/// Outcome of a control operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlResult {
    /// The harness answered.
    Success {
        /// The answer as the harness sent it.
        value: Value,
    },
    /// The operation failed.
    Failure {
        /// Why.
        error: ControlError,
    },
}
