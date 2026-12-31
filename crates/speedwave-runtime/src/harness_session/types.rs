use super::events::StreamEvent;
use crate::config::LlmProviderKind;
use speedwave_harness_protocol::VersionError;
use speedwave_harness_protocol::{OperationError as WireOperationError, OperationErrorCode};
use speedwave_llm_config::ConversationPair;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

/// What a session runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningOn {
    /// The pair.
    pub pair: ConversationPair,
    /// The kind of its configuration.
    pub kind: LlmProviderKind,
}

/// Something that happened in the session.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// An event of the conversation.
    Stream(Box<StreamEvent>),
    /// The session runs on another pair since a switch.
    Switched(RunningOn),
    /// Switching the model Speedwave imposes on the session did not work.
    ModelSwitchFailed {
        /// Model Speedwave tried to switch to.
        model: String,
        /// Why it did not work.
        reason: String,
    },
    /// The session is over; the last event.
    Ended(SessionEnd),
}

/// How a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEnd {
    /// Exit code of the harness process, when it exited by itself.
    pub exit_code: Option<i32>,
    /// Number of the signal that ended the harness process.
    pub signal: Option<i32>,
    /// Whether the caller asked for the stop.
    pub stop_requested: bool,
    /// Whether the core surfaced an error event for the end, because a turn was awaited and nobody asked for the stop.
    pub error_surfaced: bool,
}

/// The receiving end of the events of one session.
#[derive(Debug)]
pub struct SessionEvents {
    receiver: Receiver<SessionEvent>,
    ended: bool,
}

/// Why a session did not start.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// The request or the project settings hold something Speedwave does not launch with.
    #[error("{0}")]
    Refused(String),
    /// The adapter process could not be started.
    #[error("could not start the harness adapter: {0}")]
    Spawn(String),
    /// The adapter speaks another protocol version.
    #[error("{0}")]
    UnsupportedVersion(VersionError),
    /// The first message of the adapter was not a valid `ready`.
    #[error("the harness adapter did not start properly: {0}")]
    Handshake(String),
    /// The adapter ended before it said it was ready.
    #[error("the harness adapter ended before it was ready")]
    EndedBeforeReady,
    /// The adapter did not say it was ready in time.
    #[error("the harness adapter did not become ready within {} s", .0.as_secs())]
    ReadyTimeout(Duration),
    /// The first message to the adapter did not go through.
    #[error("{0}")]
    Start(#[from] SessionError),
}

/// Why an input to a running session was refused.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// No session is running.
    #[error("no active session")]
    NotRunning,
    /// The session ended; the text says how.
    #[error("{0}")]
    Ended(String),
    /// The message has no content.
    #[error("empty message")]
    EmptyMessage,
    /// The message is longer than the limit.
    #[error("user message too large: {bytes} bytes exceeds {limit} byte limit")]
    MessageTooLarge {
        /// Size of the message.
        bytes: usize,
        /// The limit.
        limit: usize,
    },
    /// The answer is longer than the limit.
    #[error("answer too long (max {limit} bytes)")]
    AnswerTooLong {
        /// The limit.
        limit: usize,
    },
    /// The protocol does not allow the message.
    #[error("{0}")]
    Invalid(String),
    /// The message did not reach the adapter.
    #[error("failed to write to the harness adapter: {0}")]
    Write(String),
}

/// Why an operation that is not a control request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationFailure {
    /// The request holds a value the harness cannot use.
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
    /// The session ended before the answer.
    SessionEnded,
}

/// A failed operation: a kind to branch on and a text to show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct OperationError {
    kind: OperationFailure,
    message: String,
}

impl SessionEvents {
    pub(super) fn new(receiver: Receiver<SessionEvent>) -> Self {
        Self {
            receiver,
            ended: false,
        }
    }

    /// The next event, waiting for it; `None` after the `Ended` event.
    pub fn recv(&mut self) -> Option<SessionEvent> {
        if self.ended {
            return None;
        }
        let event = self.receiver.recv().ok();
        self.ended = matches!(event, Some(SessionEvent::Ended(_)) | None);
        event
    }

    /// The next event, waiting for it at most `limit`.
    pub fn recv_timeout(&mut self, limit: Duration) -> Result<SessionEvent, RecvTimeoutError> {
        if self.ended {
            return Err(RecvTimeoutError::Disconnected);
        }
        let event = self.receiver.recv_timeout(limit)?;
        self.ended = matches!(event, SessionEvent::Ended(_));
        Ok(event)
    }
}

impl Iterator for SessionEvents {
    type Item = SessionEvent;

    fn next(&mut self) -> Option<SessionEvent> {
        self.recv()
    }
}

impl OperationError {
    pub(super) fn new(kind: OperationFailure, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// An error of `kind` with `message`, for tests of code that handles failed operations.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(kind: OperationFailure, message: impl Into<String>) -> Self {
        Self::new(kind, message)
    }

    pub(super) fn from_wire(error: WireOperationError) -> Self {
        let kind = match error.code {
            OperationErrorCode::InvalidRequest => OperationFailure::InvalidRequest,
            OperationErrorCode::NoSession => OperationFailure::NoSession,
            OperationErrorCode::NotFound => OperationFailure::NotFound,
            OperationErrorCode::Unreadable => OperationFailure::Unreadable,
            OperationErrorCode::Timeout => OperationFailure::Timeout,
            OperationErrorCode::Unavailable => OperationFailure::Unavailable,
        };
        Self::new(kind, error.message)
    }

    pub(super) fn ended() -> Self {
        Self::new(
            OperationFailure::SessionEnded,
            "chat session ended before the answer",
        )
    }

    pub(super) fn timed_out() -> Self {
        Self::new(
            OperationFailure::Timeout,
            "the harness adapter did not answer in time",
        )
    }

    pub(super) fn unexpected() -> Self {
        Self::new(
            OperationFailure::Unavailable,
            "the harness adapter sent an answer of the wrong kind",
        )
    }

    /// Why it failed.
    pub fn kind(&self) -> OperationFailure {
        self.kind
    }
}
